//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap Intel HDA 1.0a bus-master PCM driver
//! streaming `48 kHz` 16-bit stereo audio from any [`AudioSource`] over a 4-page cyclic BDL ring
//! using width-accurate (`8`/`16`/`32`-bit) [`HdaMmio`] register accesses and monotonic
//! [`NanoClock`] reset timing.

use core::fmt;

use badger_abi::{AudioSource, AudioVolume, AUDIO_CHANNELS};
use badger_dma::{DmaAddress, PAGE_SIZE};
use badger_x86_64::{BusFault, NanoClock};

use crate::codec::{CodecVerbBus, ConfiguredOutput, HdaCodec, JackPins};
use crate::regs::{
    HdaCapabilities, HdaMmio, HdaVerb, MmioWidth, CORBCTL_RUN, CORBRP_RST, CORBSTS_CMEI, GCTL_CRST,
    GCTL_UNSOL, HDA_FMT_48KHZ_16BIT_STEREO, ICS_ICB, ICS_IRV, OUTPUT_STREAM_TAG,
    PIN_SENSE_PRESENCE, REALTEK_COEF_NID, REG_CORBCTL, REG_CORBLBASE, REG_CORBRP, REG_CORBSIZE,
    REG_CORBSTS, REG_CORBUBASE, REG_CORBWP, REG_DPLBASE, REG_DPUBASE, REG_GCAP, REG_GCTL, REG_ICS,
    REG_ICW, REG_INTCTL, REG_IRR, REG_RINTCNT, REG_RIRBCTL, REG_RIRBLBASE, REG_RIRBSIZE,
    REG_RIRBSTS, REG_RIRBUBASE, REG_RIRBWP, REG_SSYNC, REG_STATESTS, REG_WAKEEN, RIRBCTL_DMA_EN,
    RIRBSTS_CLEAR_ALL, RIRBWP_RST, SD_CTL_HI_STRM_SHIFT, SD_CTL_RUN, SD_CTL_SRST, SD_OFF_BDLPL,
    SD_OFF_BDLPU, SD_OFF_CBL, SD_OFF_CTL_HI, SD_OFF_CTL_LO, SD_OFF_FMT, SD_OFF_LPIB, SD_OFF_LVI,
    SD_OFF_STS, SD_STS_CLEAR_ALL, VERB4_GET_PROC_COEF, VERB4_SET_AMP_GAIN_MUTE,
    VERB4_SET_COEF_INDEX, VERB_GET_PIN_SENSE, VERB_GET_POWER_STATE, VERB_SET_CONNECT_SEL,
    VERB_SET_EAPD_BTL, VERB_SET_PIN_WIDGET_CTRL, VERB_SET_POWER_STATE, VERB_SET_UNSOLICITED_ENABLE,
};

/// Total contiguous 4 KiB DMA pages required by [`IntelHdaDriver`]:
/// - Page `0`: CORB (`0x000..0x400`) + RIRB (`0x400..0xC00`) + BDL (`0xC00..0xCC0`)
/// - Pages `1..=12`: 48 KiB cyclic PCM ring buffer (`12_288` stereo 16-bit frames = `256 ms` @ 48 kHz)
pub const HDA_DMA_PAGES: usize = 13;

const CTRL_PAGE: usize = 0;
const PCM_FIRST_PAGE: usize = 1;
const PCM_PAGES: usize = 12;
const CORB_OFFSET: usize = 0x000;
const RIRB_OFFSET: usize = 0x400;
const BDL_OFFSET: usize = 0xC00;

/// Total cyclic PCM ring buffer length in bytes (`49_152` bytes = `12_288` stereo frames = `256 ms`).
pub const PCM_RING_BYTES: usize = PCM_PAGES * PAGE_SIZE;
/// Bytes per stereo 16-bit PCM frame (`2 channels × 2 bytes = 4 bytes`).
pub const PCM_FRAME_BYTES: usize = AUDIO_CHANNELS * 2;
/// Target lead maintained ahead of hardware `SD_LPIB` (`16_384` bytes = `4096` frames ≈ `85.3 ms`),
/// absorbing HiDPI GOP framebuffer repaints without underrunning.
const TARGET_LEAD_BYTES: usize = 16_384;
/// Safety margin ahead of `SD_LPIB` when re-anchoring after a stall (`1024` bytes ≈ `5.3 ms`).
const REANCHOR_LEAD_BYTES: usize = 1024;
/// Upper bound on valid lead (`TARGET_LEAD_BYTES + 1024`); any overrun wrapping `lead` above this
/// up to `~165 ms` is caught immediately instead of replaying stale cyclic ring audio.
const MAX_VALID_LEAD_BYTES: usize = TARGET_LEAD_BYTES + 1024;
/// Stack-light stereo frame chunk rendered per mixer iteration (`64` frames = `256` bytes, `R15`).
const MIX_CHUNK_FRAMES: usize = 64;

/// Minimum `GCTL.CRST = 0` hold time (`250 µs`; HDA 1.0a §4.3 minimum is `100 µs`).
const CRST_HOLD_NS: u64 = 250_000;
/// Post-reset codec link enumeration wait (`2 ms`; HDA 1.0a §4.3 minimum is `521 µs`).
const CODEC_ENUM_WAIT_NS: u64 = 2_000_000;
/// Timeout waiting for `GCTL.CRST`, `CORBCTL`, `RIRBCTL`, or `SDnCTL.SRST` transitions (`20 ms`).
const CTRL_TIMEOUT_NS: u64 = 20_000_000;
/// Timeout waiting for `CORBRP_RST` handshake (`2 ms`, tolerating self-clearing Intel chipsets).
const CORBRP_TIMEOUT_NS: u64 = 2_000_000;
/// Brief stream reset hold (`50 µs`).
const STREAM_RESET_HOLD_NS: u64 = 50_000;
/// Timeout waiting for one codec verb response over CORB/RIRB or Immediate Command (`20 ms`).
const VERB_TIMEOUT_NS: u64 = 20_000_000;
/// Safety iteration ceiling guarding against stalled fallback clocks.
const MAX_POLL_ITERS: usize = 200_000;
/// Settle delay after `Pin 0x21` `D0` + `PIN_WIDGET_CTRL = 0x00` before `GET_PIN_SENSE`
/// (`35 ms`, matching Linux `ftrace` `32 ms` settle on Realtek ALC288).
const PIN_SENSE_SETTLE_NS: u64 = 35_000_000;
/// Capless headphone amp charge-pump & depop step delay (`80 ms`, matching Linux `ftrace`
/// `0x40 -> 78 ms -> 0xB000 -> 80 ms -> 0xC0` on Realtek ALC288 `Pin 0x21`).
const HP_AMP_STEP_NS: u64 = 80_000_000;
/// Hold time in AFG `D3` during the boot power cycle (`100 ms`).
const AFG_D3_HOLD_NS: u64 = 100_000_000;
/// Settle time after the AFG reports actual `D0` before configuring widgets (`20 ms`).
const AFG_D0_SETTLE_NS: u64 = 20_000_000;
/// Upper bound for the AFG to report the requested actual power state (`50 ms`).
const AFG_POWER_TIMEOUT_NS: u64 = 50_000_000;
/// Equivalent stereo PCM frames for one `80 ms` non-blocking headphone ramp step (`3840` @ 48 kHz).
const HP_AMP_STEP_FRAMES: u32 = 3_840;
/// Stereo PCM frames pumped between non-blocking `GET_PIN_SENSE` headphone jack checks
/// (`12_000` frames = `250 ms` @ 48 kHz, zero stall on every `pump()` call).
const JACK_POLL_INTERVAL_FRAMES: u32 = 12_000;
/// Maximum `pump()` polls to wait for an in-flight `GET_PIN_SENSE` RIRB reply before resetting.
const JACK_SENSE_MAX_WAIT_POLLS: u8 = 16;

/// Typed failure returned by [`IntelHdaDriver`] initialization or streaming operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HdaFault {
    /// Underlying MMIO or DMA pool returned a [`BusFault`].
    Bus(BusFault),
    /// Controller advertised zero output streams in `GCAP`.
    NoOutputStreams,
    /// Controller failed to enter or exit global reset (`GCTL.CRST`).
    ResetTimeout,
    /// No active codecs appeared in `STATESTS` after controller reset.
    NoCodecsDetected,
    /// Failed to initialize CORB/RIRB or Immediate Command verb transport.
    VerbTransportFailed,
    /// No usable audio output DAC/pin path was discovered on any codec.
    NoAudioOutputPath,
    /// Output stream descriptor failed to reset (`SD_CTL.SRST`).
    StreamResetTimeout,
}

impl HdaFault {
    /// Short human-readable diagnostic code suitable for Settings/status displays.
    #[must_use]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Bus(_) => "BUS ERR",
            Self::NoOutputStreams => "NO OUT STREAM",
            Self::ResetTimeout => "RESET TIMEOUT",
            Self::NoCodecsDetected => "NO CODEC",
            Self::VerbTransportFailed => "CORB/RIRB ERR",
            Self::NoAudioOutputPath => "NO AUDIO PATH",
            Self::StreamResetTimeout => "STREAM RST ERR",
        }
    }
}

impl From<BusFault> for HdaFault {
    fn from(fault: BusFault) -> Self {
        Self::Bus(fault)
    }
}

impl fmt::Display for HdaFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bus(err) => write!(f, "HDA bus fault: {err:?}"),
            Self::NoOutputStreams => f.write_str("HDA controller reports zero output streams"),
            Self::ResetTimeout => f.write_str("HDA global reset timed out"),
            Self::NoCodecsDetected => f.write_str("no HDA codecs detected in STATESTS"),
            Self::VerbTransportFailed => f.write_str("HDA CORB/RIRB verb transport failed"),
            Self::NoAudioOutputPath => f.write_str("no usable HDA DAC/pin output path found"),
            Self::StreamResetTimeout => f.write_str("HDA output stream reset timed out"),
        }
    }
}

/// Safe, `#![forbid(unsafe_code)]` DMA page pool contract backing CORB, RIRB, BDL, and PCM pages.
pub trait HdaDmaPool {
    /// Returns the physical DMA bus address of `page` (`0..HDA_DMA_PAGES`).
    fn page_phys(&self, page: usize) -> Result<DmaAddress, BusFault>;

    /// Reads `dst.len()` bytes starting at `offset` within `page`.
    fn read_bytes(&self, page: usize, offset: usize, dst: &mut [u8]) -> Result<(), BusFault>;

    /// Writes `src` bytes starting at `offset` within `page`.
    fn write_bytes(&mut self, page: usize, offset: usize, src: &[u8]) -> Result<(), BusFault>;

    /// Zeroes all 4096 bytes of `page`.
    fn zero_page(&mut self, page: usize) -> Result<(), BusFault>;
}

/// Deterministic zero-heap in-memory [`HdaDmaPool`] fake for host unit tests.
pub struct FakeHdaDmaPool {
    phys_base: u64,
    pages: [[u8; PAGE_SIZE]; HDA_DMA_PAGES],
}

impl FakeHdaDmaPool {
    /// Code-free primary constructor anchored at simulated physical address `phys_base`.
    #[must_use]
    pub const fn new(phys_base: u64) -> Self {
        Self {
            phys_base,
            pages: [[0; PAGE_SIZE]; HDA_DMA_PAGES],
        }
    }

    /// Inspects raw bytes of simulated DMA page `page`.
    #[must_use]
    pub fn page(&self, page: usize) -> &[u8; PAGE_SIZE] {
        &self.pages[page]
    }
}

impl HdaDmaPool for FakeHdaDmaPool {
    fn page_phys(&self, page: usize) -> Result<DmaAddress, BusFault> {
        if page >= HDA_DMA_PAGES {
            return Err(BusFault::OutOfRange);
        }
        Ok(DmaAddress::new(
            self.phys_base + (page as u64) * (PAGE_SIZE as u64),
        ))
    }

    fn read_bytes(&self, page: usize, offset: usize, dst: &mut [u8]) -> Result<(), BusFault> {
        let end = offset.checked_add(dst.len()).ok_or(BusFault::OutOfRange)?;
        if page >= HDA_DMA_PAGES || end > PAGE_SIZE {
            return Err(BusFault::OutOfRange);
        }
        dst.copy_from_slice(&self.pages[page][offset..end]);
        Ok(())
    }

    fn write_bytes(&mut self, page: usize, offset: usize, src: &[u8]) -> Result<(), BusFault> {
        let end = offset.checked_add(src.len()).ok_or(BusFault::OutOfRange)?;
        if page >= HDA_DMA_PAGES || end > PAGE_SIZE {
            return Err(BusFault::OutOfRange);
        }
        self.pages[page][offset..end].copy_from_slice(src);
        Ok(())
    }

    fn zero_page(&mut self, page: usize) -> Result<(), BusFault> {
        if page >= HDA_DMA_PAGES {
            return Err(BusFault::OutOfRange);
        }
        self.pages[page].fill(0);
        Ok(())
    }
}

/// Typed playback gain state (eliminates separate `muted: bool` flag).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackGain {
    /// Actively scaling output samples by [`AudioVolume`].
    Active(AudioVolume),
    /// Muted while remembering the prior [`AudioVolume`] for unmuting.
    Muted(AudioVolume),
}

impl PlaybackGain {
    /// Active volume level (even when currently muted).
    #[must_use]
    pub const fn volume(self) -> AudioVolume {
        match self {
            Self::Active(v) | Self::Muted(v) => v,
        }
    }

    /// Returns `true` when silenced (either muted or volume `0%`).
    #[must_use]
    pub const fn is_silent(self) -> bool {
        match self {
            Self::Muted(_) => true,
            Self::Active(v) => v.is_silent(),
        }
    }

    /// Returns a copy with updated volume while preserving mute state.
    #[must_use]
    pub const fn with_volume(self, volume: AudioVolume) -> Self {
        match self {
            Self::Active(_) => Self::Active(volume),
            Self::Muted(_) => Self::Muted(volume),
        }
    }

    /// Returns a muted copy preserving volume.
    #[must_use]
    pub const fn muted(self) -> Self {
        Self::Muted(self.volume())
    }

    /// Returns an unmuted copy preserving volume.
    #[must_use]
    pub const fn unmuted(self) -> Self {
        Self::Active(self.volume())
    }
}

#[derive(Clone, Copy)]
enum VerbMode {
    CorbRirb {
        corb_entries: u16,
        rirb_entries: u16,
        corb_wp: u16,
        rirb_rp: u16,
    },
    Immediate,
}

/// Persistent CORB/RIRB or Immediate Command ring pointer state reused for boot & jack-sense verbs.
#[derive(Clone, Copy)]
struct VerbTransportState {
    mode: VerbMode,
}

impl VerbTransportState {
    fn open<M: HdaMmio, D: HdaDmaPool>(
        mmio: &mut M,
        dma: &mut D,
        clock: &dyn NanoClock,
    ) -> Result<Self, HdaFault> {
        let corb_szcap = ((mmio.read(REG_CORBSIZE, MmioWidth::U8)? >> 4) & 0x0F) as u8;
        let rirb_szcap = ((mmio.read(REG_RIRBSIZE, MmioWidth::U8)? >> 4) & 0x0F) as u8;

        let mode = match (select_ring_size(corb_szcap), select_ring_size(rirb_szcap)) {
            (Some((corb_code, corb_entries)), Some((rirb_code, rirb_entries))) => {
                // Stop CORB & RIRB DMA before reconfiguring ring base/size/pointers.
                mmio.write(REG_CORBCTL, MmioWidth::U8, 0)?;
                wait_for_mask(
                    mmio,
                    REG_CORBCTL,
                    MmioWidth::U8,
                    CORBCTL_RUN,
                    0,
                    clock,
                    CTRL_TIMEOUT_NS,
                )
                .ok_or(HdaFault::VerbTransportFailed)?;
                mmio.write(REG_RIRBCTL, MmioWidth::U8, 0)?;
                wait_for_mask(
                    mmio,
                    REG_RIRBCTL,
                    MmioWidth::U8,
                    RIRBCTL_DMA_EN,
                    0,
                    clock,
                    CTRL_TIMEOUT_NS,
                )
                .ok_or(HdaFault::VerbTransportFailed)?;

                mmio.write(REG_CORBSTS, MmioWidth::U8, CORBSTS_CMEI)?;
                mmio.write(REG_RIRBSTS, MmioWidth::U8, RIRBSTS_CLEAR_ALL)?;
                mmio.write(REG_CORBSIZE, MmioWidth::U8, u32::from(corb_code))?;
                mmio.write(REG_RIRBSIZE, MmioWidth::U8, u32::from(rirb_code))?;

                let ctrl_phys = dma.page_phys(CTRL_PAGE)?.raw();
                let corb_phys = ctrl_phys + (CORB_OFFSET as u64);
                let rirb_phys = ctrl_phys + (RIRB_OFFSET as u64);
                mmio.write(REG_CORBLBASE, MmioWidth::U32, corb_phys as u32)?;
                mmio.write(REG_CORBUBASE, MmioWidth::U32, (corb_phys >> 32) as u32)?;
                mmio.write(REG_RIRBLBASE, MmioWidth::U32, rirb_phys as u32)?;
                mmio.write(REG_RIRBUBASE, MmioWidth::U32, (rirb_phys >> 32) as u32)?;

                // Reset CORBRP via exact 16-bit writes (tolerating self-clearing Intel PCHs).
                mmio.write(REG_CORBWP, MmioWidth::U16, 0)?;
                mmio.write(REG_CORBRP, MmioWidth::U16, CORBRP_RST)?;
                let _ = wait_for_mask(
                    mmio,
                    REG_CORBRP,
                    MmioWidth::U16,
                    CORBRP_RST,
                    CORBRP_RST,
                    clock,
                    CORBRP_TIMEOUT_NS,
                );
                mmio.write(REG_CORBRP, MmioWidth::U16, 0)?;
                wait_for_mask(
                    mmio,
                    REG_CORBRP,
                    MmioWidth::U16,
                    CORBRP_RST,
                    0,
                    clock,
                    CTRL_TIMEOUT_NS,
                )
                .ok_or(HdaFault::VerbTransportFailed)?;

                // Reset RIRBWP & set response count = 1 via exact 16-bit writes.
                mmio.write(REG_RIRBWP, MmioWidth::U16, RIRBWP_RST)?;
                mmio.write(REG_RINTCNT, MmioWidth::U16, 1)?;

                // Start CORB & RIRB DMA via exact 8-bit writes.
                mmio.write(REG_CORBCTL, MmioWidth::U8, CORBCTL_RUN)?;
                mmio.write(REG_RIRBCTL, MmioWidth::U8, RIRBCTL_DMA_EN)?;

                VerbMode::CorbRirb {
                    corb_entries,
                    rirb_entries,
                    corb_wp: 0,
                    rirb_rp: 0,
                }
            }
            _ => VerbMode::Immediate,
        };

        Ok(Self { mode })
    }

    fn session<'a, M: HdaMmio, D: HdaDmaPool>(
        &'a mut self,
        mmio: &'a mut M,
        dma: &'a mut D,
        clock: &'a dyn NanoClock,
    ) -> HdaVerbSession<'a, M, D> {
        HdaVerbSession {
            mmio,
            dma,
            state: self,
            clock,
        }
    }

    /// Synchronizes `rirb_rp` to current `RIRBWP` (discarding prior ack/unsolicited entries) and
    /// submits one verb to CORB without waiting for a response (**0 ms stall**).
    fn submit_nonblocking<M: HdaMmio, D: HdaDmaPool>(
        &mut self,
        mmio: &mut M,
        dma: &mut D,
        verb: HdaVerb,
    ) -> bool {
        let VerbMode::CorbRirb {
            rirb_entries,
            rirb_rp,
            ..
        } = &mut self.mode
        else {
            return false;
        };
        let Ok(raw_wp) = mmio.read(REG_RIRBWP, MmioWidth::U16) else {
            return false;
        };
        let current_wp = (raw_wp & 0xFF) as u16;
        if current_wp != *rirb_rp {
            *rirb_rp = current_wp % *rirb_entries;
            let _ = mmio.write(REG_RIRBSTS, MmioWidth::U8, RIRBSTS_CLEAR_ALL);
        }
        self.enqueue_nonblocking(mmio, dma, verb)
    }

    /// Enqueues one verb into CORB and updates `CORBWP` without waiting (**0 ms stall**).
    fn enqueue_nonblocking<M: HdaMmio, D: HdaDmaPool>(
        &mut self,
        mmio: &mut M,
        dma: &mut D,
        verb: HdaVerb,
    ) -> bool {
        let VerbMode::CorbRirb {
            corb_entries,
            corb_wp,
            ..
        } = &mut self.mode
        else {
            return false;
        };
        let next_wp = (*corb_wp + 1) % *corb_entries;
        let corb_off = CORB_OFFSET + (next_wp as usize) * 4;
        if dma
            .write_bytes(CTRL_PAGE, corb_off, &verb.raw().to_le_bytes())
            .is_err()
        {
            return false;
        }
        if mmio
            .write(REG_CORBWP, MmioWidth::U16, u32::from(next_wp))
            .is_err()
        {
            return false;
        }
        *corb_wp = next_wp;
        true
    }

    /// Non-blocking check for the next solicited RIRB response (**0 ms stall**).
    fn try_read_response<M: HdaMmio, D: HdaDmaPool>(
        &mut self,
        mmio: &mut M,
        dma: &D,
    ) -> Option<u32> {
        let VerbMode::CorbRirb {
            rirb_entries,
            rirb_rp,
            ..
        } = &mut self.mode
        else {
            return None;
        };
        let wp = (mmio.read(REG_RIRBWP, MmioWidth::U16).ok()? & 0xFF) as u16;
        let mut drained = 0u8;
        while *rirb_rp != wp && drained < 8 {
            drained += 1;
            let next_rp = (*rirb_rp + 1) % *rirb_entries;
            let rirb_off = RIRB_OFFSET + (next_rp as usize) * 8;
            let mut raw = [0u8; 8];
            dma.read_bytes(CTRL_PAGE, rirb_off, &mut raw).ok()?;
            *rirb_rp = next_rp;
            let _ = mmio.write(REG_RIRBSTS, MmioWidth::U8, RIRBSTS_CLEAR_ALL);
            let response = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
            let resp_ex = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]);
            if (resp_ex & (1 << 4)) == 0 {
                return Some(response);
            }
        }
        None
    }
}

/// Zero-stall non-blocking headphone jack polling & 3-step `alc286_hp_init` ramp state machine.
#[derive(Clone, Copy)]
enum JackPollState {
    Idle {
        headphones_active: bool,
        frames_until_poll: u32,
    },
    WaitingSense {
        headphones_active: bool,
        polls_waited: u8,
    },
    /// Step 2 of Linux's Realtek ALC288 headphone power-on: wait `80 ms` after `0x40`, then unmute.
    HpRampUnmute { frames_remaining: u32 },
    /// Step 3 of Linux's Realtek ALC288 headphone power-on: wait `80 ms` after unmute, then `0xC0`.
    HpRampEnableHp { frames_remaining: u32 },
}

impl JackPollState {
    const fn headphones_active(self) -> bool {
        match self {
            Self::Idle {
                headphones_active, ..
            }
            | Self::WaitingSense {
                headphones_active, ..
            } => headphones_active,
            Self::HpRampUnmute { .. } | Self::HpRampEnableHp { .. } => true,
        }
    }
}

/// Realtek ALC288 widgets Linux `6.8` powers to `D0` on resume (AFG `0x01` + all 16
/// power-controllable widgets), captured on the real Surface Pro 3 with audible 3.5 mm headphones
/// (`docs/hardware/surface-pro3/hda-trace/02-plug-in-headphones.txt` @ `134.083654`).
const ALC288_D0_WIDGETS: [u8; 17] = [
    0x01, 0x02, 0x03, 0x06, 0x08, 0x09, 0x11, 0x12, 0x13, 0x14, 0x17, 0x18, 0x19, 0x1A, 0x1D, 0x1E,
    0x21,
];
/// Surface Pro 3 ALC288 pins Linux parks at `PIN_WIDGET_CTRL = 0x00` before the jack-sense settle
/// (speaker `0x14` and headphone `0x21` included; both are re-enabled afterwards).
const ALC288_PARKED_PINS: [u8; 7] = [0x12, 0x13, 0x14, 0x17, 0x19, 0x1A, 0x21];
/// Unused `[N/A]` ALC288 pin whose EAPD Linux enables alongside the speaker pin.
const ALC288_AUX_EAPD_PIN: u8 = 0x17;
/// Speaker pin connection index selecting `Mixer 0x0d -> DAC 0x03` on Surface Pro 3.
const ALC288_SPEAKER_CONN_INDEX: u8 = 1;
/// Headphone pin connection index selecting `Mixer 0x0c -> DAC 0x02` on Surface Pro 3.
const ALC288_HEADPHONE_CONN_INDEX: u8 = 0;
/// Headphone pin `SET_UNSOLICITED_ENABLE` payload (`enable | tag 1`).
const ALC288_HEADPHONE_UNSOL: u8 = 0x81;
/// Pin `PIN_WIDGET_CTRL` `OUT` (`0x40`).
const PIN_CTL_OUT: u8 = 0x40;
/// Pin `PIN_WIDGET_CTRL` `OUT | HP` (`0xC0`).
const PIN_CTL_OUT_HP: u8 = 0xC0;
/// `SET_EAPD_BTL` external amplifier power enable (`0x02`).
const EAPD_ENABLE: u8 = 0x02;
/// `SET_AMP_GAIN_MUTE` payload bits: output amp (`15`) + right channel (`12`), `0 dB` gain.
const AMP_SET_OUT_RIGHT: u16 = 0x9000;
/// `SET_AMP_GAIN_MUTE` payload bits: output amp (`15`) + left channel (`13`), `0 dB` gain.
const AMP_SET_OUT_LEFT: u16 = 0xA000;
/// `SET_AMP_GAIN_MUTE` mute bit (`7`).
const AMP_MUTE: u16 = 0x0080;

/// Encodes one per-channel `SET_AMP_GAIN_MUTE` write on `nid`.
const fn amp_out(codec: u8, nid: u8, payload: u16) -> HdaVerb {
    HdaVerb::cmd4(codec, nid, VERB4_SET_AMP_GAIN_MUTE, payload)
}
/// Linux waits `32 ms` between `Pin 0x21 PIN_WIDGET_CTRL = 0x00` and `GET_PIN_SENSE`.
const LINUX_SENSE_SETTLE_NS: u64 = 32_000_000;

/// Replays Linux's Realtek ALC288 headphone resume sequence (including its `32 ms` sense settle and
/// `78 ms` / `81 ms` headphone-amp ramp gaps) and returns the `GET_PIN_SENSE` word.
///
/// Hardware bisection on Surface Pro 3 (2026-12-29) proved the Linux input-pin, input-selector
/// `0x22`, ADC `0x09` and mixer `0x0b`/`0x0c`/`0x0d` amp verbs unnecessary; only the steps below
/// remain (phase 3 kept wire-exact). DAC stream/format/gain verbs are omitted (Badger OS binds
/// stream tag `1` at `0 dB`).
fn replay_linux_alc288<M: HdaMmio, D: HdaDmaPool>(
    verbs: &mut VerbTransportState,
    mmio: &mut M,
    dma: &mut D,
    clock: &dyn NanoClock,
    codec: u8,
    pins: (u8, u8),
) -> u32 {
    let (spk_pin, hp_pin) = pins;
    {
        // Phase 1: everything to `D0`, then park every pin (`Pin 0x21 = 0x00`) before sensing.
        let mut session = verbs.session(mmio, dma, clock);
        for &nid in &ALC288_D0_WIDGETS {
            let _ = session.send_verb(HdaVerb::cmd12(codec, nid, VERB_SET_POWER_STATE, 0x00));
        }
        for &nid in &ALC288_PARKED_PINS {
            let _ = session.send_verb(HdaVerb::cmd12(codec, nid, VERB_SET_PIN_WIDGET_CTRL, 0x00));
        }
    }
    delay_ns(clock, LINUX_SENSE_SETTLE_NS);
    let sense = {
        // Phase 2: sense the jack, then the 3-step capless headphone ramp `0x40 -> 0xB000 -> 0xC0`.
        let mut session = verbs.session(mmio, dma, clock);
        let sense = session
            .send_verb(HdaVerb::cmd12(codec, hp_pin, VERB_GET_PIN_SENSE, 0))
            .unwrap_or(0);
        let _ = session.send_verb(HdaVerb::cmd12(
            codec,
            hp_pin,
            VERB_SET_PIN_WIDGET_CTRL,
            PIN_CTL_OUT,
        ));
        sense
    };
    delay_ns(clock, HP_AMP_STEP_NS);
    {
        let mut session = verbs.session(mmio, dma, clock);
        let _ = session.send_verb(HdaVerb::unmute_output_amp(codec, hp_pin, 0));
    }
    delay_ns(clock, HP_AMP_STEP_NS);
    let mut session = verbs.session(mmio, dma, clock);
    let _ = session.send_verb(HdaVerb::cmd12(
        codec,
        hp_pin,
        VERB_SET_PIN_WIDGET_CTRL,
        PIN_CTL_OUT_HP,
    ));
    // Phase 3: Linux's headphones-active restore, wire-exact (the trace's repeated pin writes and
    // per-channel amp writes are required: a deduplicated variant left the headphones silent on
    // Surface Pro 3 hardware, 2026-12-29).
    let hp_sel = HdaVerb::cmd12(
        codec,
        hp_pin,
        VERB_SET_CONNECT_SEL,
        ALC288_HEADPHONE_CONN_INDEX,
    );
    let spk_sel = HdaVerb::cmd12(
        codec,
        spk_pin,
        VERB_SET_CONNECT_SEL,
        ALC288_SPEAKER_CONN_INDEX,
    );
    let spk_ctl = HdaVerb::cmd12(codec, spk_pin, VERB_SET_PIN_WIDGET_CTRL, PIN_CTL_OUT);
    let restore = [
        hp_sel,
        spk_ctl,
        spk_sel,
        amp_out(codec, spk_pin, AMP_SET_OUT_RIGHT | AMP_MUTE),
        amp_out(codec, spk_pin, AMP_SET_OUT_LEFT | AMP_MUTE),
        spk_sel,
        spk_ctl,
        amp_out(codec, hp_pin, AMP_SET_OUT_RIGHT),
        amp_out(codec, hp_pin, AMP_SET_OUT_LEFT),
        hp_sel,
        HdaVerb::cmd12(codec, hp_pin, VERB_SET_PIN_WIDGET_CTRL, PIN_CTL_OUT_HP),
        HdaVerb::cmd12(
            codec,
            hp_pin,
            VERB_SET_UNSOLICITED_ENABLE,
            ALC288_HEADPHONE_UNSOL,
        ),
        HdaVerb::cmd12(codec, spk_pin, VERB_SET_EAPD_BTL, EAPD_ENABLE),
        HdaVerb::cmd12(codec, ALC288_AUX_EAPD_PIN, VERB_SET_EAPD_BTL, EAPD_ENABLE),
    ];
    for verb in restore {
        let _ = session.send_verb(verb);
    }
    sense
}

/// Immutable jack/power telemetry captured by [`AudioRouter`] for boot diagnostics.
#[derive(Clone, Copy)]
struct RouterTelemetry {
    last_sense: u32,
    afg_boot_power: u32,
}

impl RouterTelemetry {
    const fn with_sense(self, last_sense: u32) -> Self {
        Self {
            last_sense,
            afg_boot_power: self.afg_boot_power,
        }
    }
}

/// Cohesive codec output & non-blocking headphone jack router (strictly 5 fields).
struct AudioRouter {
    output: ConfiguredOutput,
    pins: JackPins,
    verbs: VerbTransportState,
    jack: JackPollState,
    telemetry: RouterTelemetry,
}

impl AudioRouter {
    fn init<M: HdaMmio, D: HdaDmaPool>(
        output: ConfiguredOutput,
        pins: JackPins,
        mut verbs: VerbTransportState,
        mmio: &mut M,
        dma: &mut D,
        clock: &dyn NanoClock,
        afg_boot_power: u32,
    ) -> Self {
        let mut last_sense = 0u32;
        let mut headphones_active = false;
        let is_alc288 = output.vendor_id() == 0x10EC_0288;
        if let (Some(spk_pin), Some(hp_pin)) = (pins.speaker_pin(), pins.headphone_pin()) {
            if spk_pin != hp_pin && is_alc288 {
                last_sense = replay_linux_alc288(
                    &mut verbs,
                    mmio,
                    dma,
                    clock,
                    output.codec_addr(),
                    (spk_pin, hp_pin),
                );
                headphones_active = (last_sense & PIN_SENSE_PRESENCE) != 0;
                if !headphones_active {
                    // Linux's captured sequence is the headphones-active state; restore speakers.
                    let mut session = verbs.session(mmio, dma, clock);
                    let _ = session.send_verb(HdaVerb::unmute_output_amp(
                        output.codec_addr(),
                        spk_pin,
                        0,
                    ));
                }
            } else if spk_pin != hp_pin {
                let codec = output.codec_addr();
                // Exact Linux `ftrace` Realtek ALC288 sequence:
                // 1) Set `Pin 0x21` `PIN_WIDGET_CTRL = 0x00`, wait `35 ms`, read `GET_PIN_SENSE`.
                {
                    let mut session = verbs.session(mmio, dma, clock);
                    let _ = session.send_verb(HdaVerb::cmd12(
                        codec,
                        hp_pin,
                        VERB_SET_PIN_WIDGET_CTRL,
                        0x00,
                    ));
                }
                delay_ns(clock, PIN_SENSE_SETTLE_NS);
                {
                    let mut session = verbs.session(mmio, dma, clock);
                    last_sense = session
                        .send_verb(HdaVerb::cmd12(codec, hp_pin, VERB_GET_PIN_SENSE, 0))
                        .unwrap_or(0);
                    headphones_active = (last_sense & PIN_SENSE_PRESENCE) != 0;
                    // 2) Step 1 of capless HP charge-pump ramp: `OUT` only (`0x40`).
                    let _ = session.send_verb(HdaVerb::cmd12(
                        codec,
                        hp_pin,
                        VERB_SET_PIN_WIDGET_CTRL,
                        0x40,
                    ));
                }
                delay_ns(clock, HP_AMP_STEP_NS);
                {
                    let mut session = verbs.session(mmio, dma, clock);
                    // 3) Step 2: unmute `Pin 0x21` output amp (`0xB000`).
                    let _ = session.send_verb(HdaVerb::unmute_output_amp(codec, hp_pin, 0));
                }
                delay_ns(clock, HP_AMP_STEP_NS);
                {
                    let mut session = verbs.session(mmio, dma, clock);
                    // 4) Step 3: enable `OUT | HP` (`0xC0`) and route speaker (conn sel is owned by codec setup).
                    let _ = session.send_verb(HdaVerb::cmd12(
                        codec,
                        hp_pin,
                        VERB_SET_PIN_WIDGET_CTRL,
                        0xC0,
                    ));
                    let spk_verb = if headphones_active {
                        HdaVerb::mute_output_amp(codec, spk_pin)
                    } else {
                        HdaVerb::unmute_output_amp(codec, spk_pin, 0)
                    };
                    let _ = session.send_verb(spk_verb);
                }
            }
        }
        Self {
            output,
            pins,
            verbs,
            jack: JackPollState::Idle {
                headphones_active,
                frames_until_poll: JACK_POLL_INTERVAL_FRAMES,
            },
            telemetry: RouterTelemetry {
                last_sense,
                afg_boot_power,
            },
        }
    }

    const fn output(&self) -> ConfiguredOutput {
        self.output
    }

    const fn headphones_active(&self) -> bool {
        self.jack.headphones_active()
    }

    const fn last_sense(&self) -> u32 {
        self.telemetry.last_sense
    }

    const fn afg_boot_power(&self) -> u32 {
        self.telemetry.afg_boot_power
    }

    /// Advances the zero-stall non-blocking `GET_PIN_SENSE` & headphone ramp state machine.
    fn poll_jack<M: HdaMmio, D: HdaDmaPool>(
        &mut self,
        mmio: &mut M,
        dma: &mut D,
        frames_pumped: usize,
    ) {
        let (Some(spk_pin), Some(hp_pin)) = (self.pins.speaker_pin(), self.pins.headphone_pin())
        else {
            return;
        };
        if spk_pin == hp_pin {
            return;
        }
        let codec = self.output.codec_addr();
        let pumped = frames_pumped as u32;
        match self.jack {
            JackPollState::Idle {
                headphones_active,
                frames_until_poll,
            } => {
                let remaining = frames_until_poll.saturating_sub(pumped);
                if remaining == 0 {
                    if self.verbs.submit_nonblocking(
                        mmio,
                        dma,
                        HdaVerb::cmd12(codec, hp_pin, VERB_GET_PIN_SENSE, 0),
                    ) {
                        self.jack = JackPollState::WaitingSense {
                            headphones_active,
                            polls_waited: 0,
                        };
                    } else {
                        self.jack = JackPollState::Idle {
                            headphones_active,
                            frames_until_poll: JACK_POLL_INTERVAL_FRAMES,
                        };
                    }
                } else {
                    self.jack = JackPollState::Idle {
                        headphones_active,
                        frames_until_poll: remaining,
                    };
                }
            }
            JackPollState::WaitingSense {
                headphones_active,
                polls_waited,
            } => {
                if let Some(sense) = self.verbs.try_read_response(mmio, dma) {
                    self.telemetry = self.telemetry.with_sense(sense);
                    let plugged = (sense & PIN_SENSE_PRESENCE) != 0;
                    if plugged && !headphones_active {
                        // Plugged in live: mute speakers immediately and run Linux's non-blocking
                        // 3-step `0x40 -> 80 ms -> 0xB000 -> 80 ms -> 0xC0` HP charge-pump ramp.
                        let _ = self.verbs.enqueue_nonblocking(
                            mmio,
                            dma,
                            HdaVerb::mute_output_amp(codec, spk_pin),
                        );
                        let _ = self.verbs.enqueue_nonblocking(
                            mmio,
                            dma,
                            HdaVerb::cmd12(codec, hp_pin, VERB_SET_PIN_WIDGET_CTRL, 0x40),
                        );
                        self.jack = JackPollState::HpRampUnmute {
                            frames_remaining: HP_AMP_STEP_FRAMES,
                        };
                    } else if !plugged && headphones_active {
                        let _ = self.verbs.enqueue_nonblocking(
                            mmio,
                            dma,
                            HdaVerb::unmute_output_amp(codec, spk_pin, 0),
                        );
                        self.jack = JackPollState::Idle {
                            headphones_active: false,
                            frames_until_poll: JACK_POLL_INTERVAL_FRAMES,
                        };
                    } else {
                        self.jack = JackPollState::Idle {
                            headphones_active: plugged,
                            frames_until_poll: JACK_POLL_INTERVAL_FRAMES,
                        };
                    }
                } else if polls_waited >= JACK_SENSE_MAX_WAIT_POLLS {
                    self.jack = JackPollState::Idle {
                        headphones_active,
                        frames_until_poll: JACK_POLL_INTERVAL_FRAMES,
                    };
                } else {
                    self.jack = JackPollState::WaitingSense {
                        headphones_active,
                        polls_waited: polls_waited + 1,
                    };
                }
            }
            JackPollState::HpRampUnmute { frames_remaining } => {
                let remaining = frames_remaining.saturating_sub(pumped);
                if remaining == 0 {
                    let _ = self.verbs.enqueue_nonblocking(
                        mmio,
                        dma,
                        HdaVerb::unmute_output_amp(codec, hp_pin, 0),
                    );
                    self.jack = JackPollState::HpRampEnableHp {
                        frames_remaining: HP_AMP_STEP_FRAMES,
                    };
                } else {
                    self.jack = JackPollState::HpRampUnmute {
                        frames_remaining: remaining,
                    };
                }
            }
            JackPollState::HpRampEnableHp { frames_remaining } => {
                let remaining = frames_remaining.saturating_sub(pumped);
                if remaining == 0 {
                    let _ = self.verbs.enqueue_nonblocking(
                        mmio,
                        dma,
                        HdaVerb::cmd12(codec, hp_pin, VERB_SET_PIN_WIDGET_CTRL, 0xC0),
                    );
                    self.jack = JackPollState::Idle {
                        headphones_active: true,
                        frames_until_poll: JACK_POLL_INTERVAL_FRAMES,
                    };
                } else {
                    self.jack = JackPollState::HpRampEnableHp {
                        frames_remaining: remaining,
                    };
                }
            }
        }
    }
}

struct HdaVerbSession<'a, M, D> {
    mmio: &'a mut M,
    dma: &'a mut D,
    state: &'a mut VerbTransportState,
    clock: &'a dyn NanoClock,
}

impl<M: HdaMmio, D: HdaDmaPool> CodecVerbBus for HdaVerbSession<'_, M, D> {
    fn send_verb(&mut self, verb: HdaVerb) -> Option<u32> {
        let start = self.clock.now_ns();

        match &mut self.state.mode {
            VerbMode::CorbRirb {
                corb_entries,
                rirb_entries,
                corb_wp,
                rirb_rp,
            } => {
                // Drain any pending unsolicited responses so `rirb_rp` stays aligned with `RIRBWP`.
                let current_wp = (self.mmio.read(REG_RIRBWP, MmioWidth::U16).ok()? & 0xFF) as u16;
                if current_wp != *rirb_rp {
                    *rirb_rp = current_wp % *rirb_entries;
                    let _ = self
                        .mmio
                        .write(REG_RIRBSTS, MmioWidth::U8, RIRBSTS_CLEAR_ALL);
                }

                let next_wp = (*corb_wp + 1) % *corb_entries;
                let corb_off = CORB_OFFSET + (next_wp as usize) * 4;
                self.dma
                    .write_bytes(CTRL_PAGE, corb_off, &verb.raw().to_le_bytes())
                    .ok()?;
                // Exact 16-bit write to CORBWP (0x48) so adjacent CORBRP (0x4A) is never touched!
                self.mmio
                    .write(REG_CORBWP, MmioWidth::U16, u32::from(next_wp))
                    .ok()?;
                *corb_wp = next_wp;

                for _ in 0..MAX_POLL_ITERS {
                    let wp = (self.mmio.read(REG_RIRBWP, MmioWidth::U16).ok()? & 0xFF) as u16;
                    if wp != *rirb_rp {
                        let next_rp = (*rirb_rp + 1) % *rirb_entries;
                        let rirb_off = RIRB_OFFSET + (next_rp as usize) * 8;
                        let mut raw = [0u8; 8];
                        self.dma.read_bytes(CTRL_PAGE, rirb_off, &mut raw).ok()?;
                        *rirb_rp = next_rp;
                        let _ = self
                            .mmio
                            .write(REG_RIRBSTS, MmioWidth::U8, RIRBSTS_CLEAR_ALL);
                        let response = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
                        let resp_ex = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]);
                        if (resp_ex & (1 << 4)) != 0 {
                            continue;
                        }
                        return Some(response);
                    }
                    if self.clock.now_ns().saturating_sub(start) >= VERB_TIMEOUT_NS {
                        break;
                    }
                }
                None
            }
            VerbMode::Immediate => {
                wait_for_mask(
                    self.mmio,
                    REG_ICS,
                    MmioWidth::U16,
                    ICS_ICB,
                    0,
                    self.clock,
                    VERB_TIMEOUT_NS,
                )?;
                self.mmio.write(REG_ICS, MmioWidth::U16, ICS_IRV).ok()?;
                self.mmio.write(REG_ICW, MmioWidth::U32, verb.raw()).ok()?;
                self.mmio.write(REG_ICS, MmioWidth::U16, ICS_ICB).ok()?;
                for _ in 0..MAX_POLL_ITERS {
                    let ics = self.mmio.read(REG_ICS, MmioWidth::U16).ok()?;
                    if (ics & ICS_ICB) == 0 && (ics & ICS_IRV) != 0 {
                        let resp = self.mmio.read(REG_IRR, MmioWidth::U32).ok()?;
                        let _ = self.mmio.write(REG_ICS, MmioWidth::U16, ICS_IRV);
                        return Some(resp);
                    }
                    if self.clock.now_ns().saturating_sub(start) >= VERB_TIMEOUT_NS {
                        break;
                    }
                }
                None
            }
        }
    }
}

/// Cyclic 4-page BDL output stream state encapsulating hardware `SD_LPIB` tracking and ring writes.
struct PcmRing {
    sd_offset: usize,
    write_pos: usize,
}

impl PcmRing {
    fn start<M: HdaMmio, D: HdaDmaPool>(
        mmio: &mut M,
        dma: &mut D,
        sd_offset: usize,
        clock: &dyn NanoClock,
    ) -> Result<Self, HdaFault> {
        // Stop stream and clear latched RW1C status bits via exact 8-bit writes.
        mmio.write(sd_offset + SD_OFF_CTL_LO, MmioWidth::U8, 0)?;
        wait_for_mask(
            mmio,
            sd_offset + SD_OFF_CTL_LO,
            MmioWidth::U8,
            SD_CTL_RUN,
            0,
            clock,
            CTRL_TIMEOUT_NS,
        )
        .ok_or(HdaFault::StreamResetTimeout)?;
        mmio.write(sd_offset + SD_OFF_STS, MmioWidth::U8, SD_STS_CLEAR_ALL)?;

        // Assert stream reset (`SRST`), hold briefly, then deassert.
        mmio.write(sd_offset + SD_OFF_CTL_LO, MmioWidth::U8, SD_CTL_SRST)?;
        wait_for_mask(
            mmio,
            sd_offset + SD_OFF_CTL_LO,
            MmioWidth::U8,
            SD_CTL_SRST,
            SD_CTL_SRST,
            clock,
            CTRL_TIMEOUT_NS,
        )
        .ok_or(HdaFault::StreamResetTimeout)?;
        delay_ns(clock, STREAM_RESET_HOLD_NS);
        mmio.write(sd_offset + SD_OFF_CTL_LO, MmioWidth::U8, 0)?;
        wait_for_mask(
            mmio,
            sd_offset + SD_OFF_CTL_LO,
            MmioWidth::U8,
            SD_CTL_SRST,
            0,
            clock,
            CTRL_TIMEOUT_NS,
        )
        .ok_or(HdaFault::StreamResetTimeout)?;
        delay_ns(clock, STREAM_RESET_HOLD_NS);
        mmio.write(sd_offset + SD_OFF_STS, MmioWidth::U8, SD_STS_CLEAR_ALL)?;

        for i in 0..PCM_PAGES {
            let buf_phys = dma.page_phys(PCM_FIRST_PAGE + i)?.raw();
            let mut entry = [0u8; 16];
            entry[0..8].copy_from_slice(&buf_phys.to_le_bytes());
            entry[8..12].copy_from_slice(&(PAGE_SIZE as u32).to_le_bytes());
            dma.write_bytes(CTRL_PAGE, BDL_OFFSET + i * 16, &entry)?;
        }

        let bdl_phys = dma.page_phys(CTRL_PAGE)?.raw() + (BDL_OFFSET as u64);
        mmio.write(sd_offset + SD_OFF_BDLPL, MmioWidth::U32, bdl_phys as u32)?;
        mmio.write(
            sd_offset + SD_OFF_BDLPU,
            MmioWidth::U32,
            (bdl_phys >> 32) as u32,
        )?;
        mmio.write(
            sd_offset + SD_OFF_CBL,
            MmioWidth::U32,
            PCM_RING_BYTES as u32,
        )?;
        // Exact 16-bit writes for SDnLVI (0x0C) and SDnFMT (0x12) — never touches RO SDnFIFOS!
        mmio.write(
            sd_offset + SD_OFF_LVI,
            MmioWidth::U16,
            (PCM_PAGES - 1) as u32,
        )?;
        mmio.write(
            sd_offset + SD_OFF_FMT,
            MmioWidth::U16,
            u32::from(HDA_FMT_48KHZ_16BIT_STEREO),
        )?;

        // Two-step start: program STRM tag in SDnCTL[23:16] and clear STS, then set RUN in SDnCTL[7:0].
        mmio.write(
            sd_offset + SD_OFF_CTL_HI,
            MmioWidth::U8,
            u32::from(OUTPUT_STREAM_TAG) << SD_CTL_HI_STRM_SHIFT,
        )?;
        mmio.write(sd_offset + SD_OFF_STS, MmioWidth::U8, SD_STS_CLEAR_ALL)?;
        mmio.write(sd_offset + SD_OFF_CTL_LO, MmioWidth::U8, SD_CTL_RUN)?;

        Ok(Self {
            sd_offset,
            write_pos: TARGET_LEAD_BYTES,
        })
    }

    fn lpib<M: HdaMmio>(&self, mmio: &M) -> Result<u32, HdaFault> {
        Ok(mmio.read(self.sd_offset + SD_OFF_LPIB, MmioWidth::U32)?)
    }

    fn refill<M: HdaMmio, D: HdaDmaPool>(
        &mut self,
        mmio: &M,
        dma: &mut D,
        gain: PlaybackGain,
        source: &mut dyn AudioSource,
    ) -> Result<usize, HdaFault> {
        let raw_lpib = self.lpib(mmio)? as usize;
        let lpib = (raw_lpib % PCM_RING_BYTES) & !(PCM_FRAME_BYTES - 1);

        let mut lead = (self.write_pos + PCM_RING_BYTES - lpib) % PCM_RING_BYTES;
        if lead > MAX_VALID_LEAD_BYTES {
            self.write_pos = (lpib + REANCHOR_LEAD_BYTES) % PCM_RING_BYTES;
            lead = REANCHOR_LEAD_BYTES;
        }
        if lead >= TARGET_LEAD_BYTES {
            return Ok(0);
        }

        let mut bytes_needed = (TARGET_LEAD_BYTES - lead) & !(PCM_FRAME_BYTES - 1);
        let mut total_frames = 0usize;
        let mut frames = [[0i16; 2]; MIX_CHUNK_FRAMES];
        let mut raw = [0u8; MIX_CHUNK_FRAMES * PCM_FRAME_BYTES];

        while bytes_needed >= PCM_FRAME_BYTES {
            let chunk_frames = (bytes_needed / PCM_FRAME_BYTES).min(MIX_CHUNK_FRAMES);
            let byte_count = chunk_frames * PCM_FRAME_BYTES;

            if gain.is_silent() {
                raw[..byte_count].fill(0);
            } else {
                source.mix_stereo_i16(&mut frames[..chunk_frames]);
                let vol = gain.volume();
                for (i, &frame) in frames[..chunk_frames].iter().enumerate() {
                    let [l, r] = vol.scale_frame(frame);
                    let base = i * PCM_FRAME_BYTES;
                    raw[base..base + 2].copy_from_slice(&l.to_le_bytes());
                    raw[base + 2..base + 4].copy_from_slice(&r.to_le_bytes());
                }
            }

            self.write_bytes(dma, &raw[..byte_count])?;
            bytes_needed -= byte_count;
            total_frames += chunk_frames;
        }

        Ok(total_frames)
    }

    fn write_bytes<D: HdaDmaPool>(&mut self, dma: &mut D, mut data: &[u8]) -> Result<(), HdaFault> {
        while !data.is_empty() {
            let page_idx = PCM_FIRST_PAGE + (self.write_pos / PAGE_SIZE);
            let page_off = self.write_pos % PAGE_SIZE;
            let take = (PAGE_SIZE - page_off).min(data.len());
            dma.write_bytes(page_idx, page_off, &data[..take])?;
            self.write_pos = (self.write_pos + take) % PCM_RING_BYTES;
            data = &data[take..];
        }
        Ok(())
    }
}

/// Immutable live hardware register snapshot of the active output stream descriptor (4 fields).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HdaStreamSnapshot {
    sd_offset: u16,
    ctl_sts: u32,
    fmt: u16,
    lpib: u32,
}

impl HdaStreamSnapshot {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(sd_offset: u16, ctl_sts: u32, fmt: u16, lpib: u32) -> Self {
        Self {
            sd_offset,
            ctl_sts,
            fmt,
            lpib,
        }
    }

    /// Output stream descriptor MMIO offset (e.g. `0x100`).
    #[must_use]
    pub const fn sd_offset(self) -> u16 {
        self.sd_offset
    }

    /// `SDnCTL[7:0]` (`SRST` bit 0, `RUN` bit 1).
    #[must_use]
    pub const fn ctl_lo(self) -> u8 {
        (self.ctl_sts & 0xFF) as u8
    }

    /// `SDnCTL[23:16]` (`STRM` in bits 7:4).
    #[must_use]
    pub const fn ctl_hi(self) -> u8 {
        ((self.ctl_sts >> 16) & 0xFF) as u8
    }

    /// `SDnSTS` (`BCIS`, `FIFOE`, `DESE`, `FIFORDY`).
    #[must_use]
    pub const fn sts(self) -> u8 {
        ((self.ctl_sts >> 24) & 0xFF) as u8
    }

    /// Active `SDnFMT` word (`0x0011` = 48 kHz 16-bit stereo).
    #[must_use]
    pub const fn fmt(self) -> u16 {
        self.fmt
    }

    /// Live `SDnLPIB` byte counter.
    #[must_use]
    pub const fn lpib(self) -> u32 {
        self.lpib
    }
}

/// Active Intel High Definition Audio (`HDA 1.0a`) output stream driver pumping `48 kHz` 16-bit
/// stereo PCM frames from any [`AudioSource`] into a 12-page cyclic BDL DMA ring with zero-stall
/// non-blocking headphone jack switching (5 cohesive attributes, zero leaked MMIO/DMA handles).
pub struct IntelHdaDriver<M, D> {
    mmio: M,
    dma: D,
    router: AudioRouter,
    ring: PcmRing,
    gain: PlaybackGain,
}

impl<M: HdaMmio, D: HdaDmaPool> IntelHdaDriver<M, D> {
    /// Resets the Intel HDA controller using `clock`, enumerates codecs, configures an active
    /// `48 kHz` 16-bit stereo output path, and starts the cyclic BDL output DMA engine.
    pub fn probe_and_init(
        mut mmio: M,
        mut dma: D,
        clock: &dyn NanoClock,
    ) -> Result<Self, HdaFault> {
        let caps = HdaCapabilities::from_gcap(mmio.read(REG_GCAP, MmioWidth::U16)? as u16);
        if caps.output_streams() == 0 {
            return Err(HdaFault::NoOutputStreams);
        }

        mmio.write(REG_INTCTL, MmioWidth::U32, 0)?;
        mmio.write(REG_WAKEEN, MmioWidth::U16, 0)?;
        mmio.write(REG_STATESTS, MmioWidth::U16, 0x7FFF)?;

        // Assert global reset (`GCTL.CRST = 0`) and hold for >= 250 µs per HDA 1.0a §4.3.
        let gctl = mmio.read(REG_GCTL, MmioWidth::U32)?;
        mmio.write(REG_GCTL, MmioWidth::U32, gctl & !GCTL_CRST)?;
        wait_for_mask(
            &mmio,
            REG_GCTL,
            MmioWidth::U32,
            GCTL_CRST,
            0,
            clock,
            CTRL_TIMEOUT_NS,
        )
        .ok_or(HdaFault::ResetTimeout)?;
        delay_ns(clock, CRST_HOLD_NS);

        // Release reset (`GCTL.CRST = 1`) and wait >= 2 ms for link codecs to assert `STATESTS`.
        // Also accept unsolicited responses (`GCTL.UNSOL`), exactly like Linux `azx_init_chip`.
        mmio.write(REG_GCTL, MmioWidth::U32, GCTL_CRST | GCTL_UNSOL)?;
        wait_for_mask(
            &mmio,
            REG_GCTL,
            MmioWidth::U32,
            GCTL_CRST,
            GCTL_CRST,
            clock,
            CTRL_TIMEOUT_NS,
        )
        .ok_or(HdaFault::ResetTimeout)?;
        delay_ns(clock, CODEC_ENUM_WAIT_NS);

        // Clear stale stream sync / DMA position buffer pointers left by firmware.
        mmio.write(REG_SSYNC, MmioWidth::U32, 0)?;
        mmio.write(REG_DPLBASE, MmioWidth::U32, 0)?;
        mmio.write(REG_DPUBASE, MmioWidth::U32, 0)?;

        let mut statests = (mmio.read(REG_STATESTS, MmioWidth::U16)? & 0x7FFF) as u16;
        if statests == 0 {
            let start = clock.now_ns();
            for _ in 0..MAX_POLL_ITERS {
                statests = (mmio.read(REG_STATESTS, MmioWidth::U16)? & 0x7FFF) as u16;
                if statests != 0 || clock.now_ns().saturating_sub(start) >= CTRL_TIMEOUT_NS {
                    break;
                }
            }
        }
        if statests == 0 {
            return Err(HdaFault::NoCodecsDetected);
        }

        for page in 0..HDA_DMA_PAGES {
            dma.zero_page(page)?;
        }

        let mut verbs = VerbTransportState::open(&mut mmio, &mut dma, clock)?;
        let mut configured: Option<(ConfiguredOutput, JackPins, u32)> = None;
        for codec in 0u8..15 {
            if (statests & (1u16 << codec)) != 0 {
                let afg = {
                    let mut session = verbs.session(&mut mmio, &mut dma, clock);
                    HdaCodec::new(&mut session, codec).audio_function_group()
                };
                let afg_boot_power = afg.map_or(0, |afg| {
                    cycle_afg_power(&mut verbs, &mut mmio, &mut dma, clock, codec, afg)
                });
                let mut session = verbs.session(&mut mmio, &mut dma, clock);
                if let Some((found, pins)) =
                    HdaCodec::new(&mut session, codec).configure_output_with_pins()
                {
                    if found.has_analog_pins() {
                        configured = Some((found, pins, afg_boot_power));
                        break;
                    }
                    if configured.is_none() {
                        configured = Some((found, pins, afg_boot_power));
                    }
                }
            }
        }
        let (output, pins, afg_boot_power) = configured.ok_or(HdaFault::NoAudioOutputPath)?;
        let router = AudioRouter::init(
            output,
            pins,
            verbs,
            &mut mmio,
            &mut dma,
            clock,
            afg_boot_power,
        );
        let ring = PcmRing::start(&mut mmio, &mut dma, caps.output_stream0_offset(), clock)?;

        Ok(Self {
            mmio,
            dma,
            router,
            ring,
            gain: PlaybackGain::Active(AudioVolume::DEFAULT),
        })
    }

    /// Discovered codec & output path metadata.
    #[must_use]
    pub const fn configured_output(&self) -> ConfiguredOutput {
        self.router.output()
    }

    /// Returns `true` when audio is currently routed to the 3.5 mm headphone jack.
    #[must_use]
    pub const fn headphones_active(&self) -> bool {
        self.router.headphones_active()
    }

    /// Returns the most recent raw `GET_PIN_SENSE` word read from the headphone jack pin.
    #[must_use]
    pub const fn last_pin_sense(&self) -> u32 {
        self.router.last_sense()
    }

    /// Raw AFG `GET_POWER_STATE` word left by firmware, read before the boot `D3 -> D0` cycle
    /// (bits `3:0` = set, `7:4` = actual, bit `10` = `PS-SettingsReset`).
    #[must_use]
    pub const fn afg_boot_power(&self) -> u32 {
        self.router.afg_boot_power()
    }

    /// Sends one diagnostic codec verb synchronously and returns its 32-bit response.
    pub fn send_diag_verb(&mut self, verb: HdaVerb, clock: &dyn NanoClock) -> Option<u32> {
        let mut session = self
            .router
            .verbs
            .session(&mut self.mmio, &mut self.dma, clock);
        session.send_verb(verb)
    }

    /// Reads one Realtek `Node 0x20` vendor processing coefficient register for boot diagnostics.
    pub fn read_vendor_coef(&mut self, index: u16, clock: &dyn NanoClock) -> Option<u16> {
        let codec = self.router.output().codec_addr();
        let mut session = self
            .router
            .verbs
            .session(&mut self.mmio, &mut self.dma, clock);
        let _ = session.send_verb(HdaVerb::cmd4(
            codec,
            REALTEK_COEF_NID,
            VERB4_SET_COEF_INDEX,
            index,
        ));
        session
            .send_verb(HdaVerb::cmd4(
                codec,
                REALTEK_COEF_NID,
                VERB4_GET_PROC_COEF,
                0x0000,
            ))
            .map(|raw| raw as u16)
    }

    /// Current playback gain state.
    #[must_use]
    pub const fn gain(&self) -> PlaybackGain {
        self.gain
    }

    /// Reads the live hardware Link Position in Buffer (`SDnLPIB`) byte counter.
    pub fn lpib(&self) -> Result<u32, HdaFault> {
        self.ring.lpib(&self.mmio)
    }

    /// Reads a live diagnostic snapshot of the output stream descriptor registers.
    pub fn stream_snapshot(&self) -> Result<HdaStreamSnapshot, HdaFault> {
        let base = self.ring.sd_offset;
        let ctl_lo = self.mmio.read(base + SD_OFF_CTL_LO, MmioWidth::U8)? & 0xFF;
        let ctl_hi = self.mmio.read(base + SD_OFF_CTL_HI, MmioWidth::U8)? & 0xFF;
        let sts = self.mmio.read(base + SD_OFF_STS, MmioWidth::U8)? & 0xFF;
        let fmt = self.mmio.read(base + SD_OFF_FMT, MmioWidth::U16)? as u16;
        let lpib = self.ring.lpib(&self.mmio)?;
        let ctl_sts = ctl_lo | (ctl_hi << 16) | (sts << 24);
        Ok(HdaStreamSnapshot::new(base as u16, ctl_sts, fmt, lpib))
    }

    /// Updates software volume scaling (`0..=100`).
    pub fn set_volume(&mut self, volume: AudioVolume) {
        self.gain = self.gain.with_volume(volume);
    }

    /// Mutes playback immediately on the next ring refill.
    pub fn mute(&mut self) {
        self.gain = self.gain.muted();
    }

    /// Unmutes playback restoring the previous volume level.
    pub fn unmute(&mut self) {
        self.gain = self.gain.unmuted();
    }

    /// Reads hardware `SD_LPIB`, refills the cyclic PCM ring from `source` up to the target lead
    /// window (`~85 ms`), and advances the zero-stall non-blocking headphone jack poller, returning
    /// the number of stereo 16-bit frames written.
    pub fn pump(&mut self, source: &mut dyn AudioSource) -> Result<usize, HdaFault> {
        let frames = self
            .ring
            .refill(&self.mmio, &mut self.dma, self.gain, source)?;
        self.router.poll_jack(&mut self.mmio, &mut self.dma, frames);
        Ok(frames)
    }

    /// Cleanly halts the output stream DMA engine and disables CORB/RIRB DMA so shared DMA pages
    /// can be safely reused when discarding a controller (e.g. 0-pin HDMI) and probing another.
    pub fn stop(&mut self, clock: &dyn NanoClock) {
        let _ = self
            .mmio
            .write(self.ring.sd_offset + SD_OFF_CTL_LO, MmioWidth::U8, 0);
        let _ = wait_for_mask(
            &self.mmio,
            self.ring.sd_offset + SD_OFF_CTL_LO,
            MmioWidth::U8,
            SD_CTL_RUN,
            0,
            clock,
            CTRL_TIMEOUT_NS,
        );
        let _ = self.mmio.write(
            self.ring.sd_offset + SD_OFF_STS,
            MmioWidth::U8,
            SD_STS_CLEAR_ALL,
        );
        let _ = self.mmio.write(REG_CORBCTL, MmioWidth::U8, 0);
        let _ = wait_for_mask(
            &self.mmio,
            REG_CORBCTL,
            MmioWidth::U8,
            CORBCTL_RUN,
            0,
            clock,
            CTRL_TIMEOUT_NS,
        );
        let _ = self.mmio.write(REG_RIRBCTL, MmioWidth::U8, 0);
    }
}

const fn select_ring_size(szcap: u8) -> Option<(u8, u16)> {
    if (szcap & 0x04) != 0 {
        Some((0x02, 256))
    } else if (szcap & 0x02) != 0 {
        Some((0x01, 16))
    } else if (szcap & 0x01) != 0 {
        Some((0x00, 2))
    } else {
        None
    }
}

fn delay_ns(clock: &dyn NanoClock, duration_ns: u64) {
    // Deadline-only wait (no iteration cap): a fixed `MAX_POLL_ITERS` bound silently truncated
    // the `35 ms` jack-sense settle and `80 ms` headphone ramp steps on real HPET hardware.
    let start = clock.now_ns();
    while clock.now_ns().saturating_sub(start) < duration_ns {
        core::hint::spin_loop();
    }
}

/// Runs a timed Audio Function Group `D3 -> D0` power cycle (mirroring every Linux
/// runtime-resume seen in the Surface Pro 3 `ftrace`, where `GET_POWER_STATE` reports
/// `PS-SettingsReset = 0x400` right before the 3.5 mm headphone amp becomes audible) and returns
/// the raw firmware-handoff `GET_POWER_STATE` word read before the cycle.
fn cycle_afg_power<M: HdaMmio, D: HdaDmaPool>(
    verbs: &mut VerbTransportState,
    mmio: &mut M,
    dma: &mut D,
    clock: &dyn NanoClock,
    codec: u8,
    afg: u8,
) -> u32 {
    let boot_power = {
        let mut session = verbs.session(mmio, dma, clock);
        let state = session
            .send_verb(HdaVerb::cmd12(codec, afg, VERB_GET_POWER_STATE, 0))
            .unwrap_or(0);
        let _ = session.send_verb(HdaVerb::cmd12(codec, afg, VERB_SET_POWER_STATE, 0x03));
        state
    };
    wait_afg_power(verbs, mmio, dma, clock, codec, afg, 0x03);
    delay_ns(clock, AFG_D3_HOLD_NS);
    {
        let mut session = verbs.session(mmio, dma, clock);
        let _ = session.send_verb(HdaVerb::cmd12(codec, afg, VERB_SET_POWER_STATE, 0x00));
    }
    wait_afg_power(verbs, mmio, dma, clock, codec, afg, 0x00);
    delay_ns(clock, AFG_D0_SETTLE_NS);
    boot_power
}

/// Polls `GET_POWER_STATE` until the AFG's actual power state (bits `7:4`) equals `target`.
fn wait_afg_power<M: HdaMmio, D: HdaDmaPool>(
    verbs: &mut VerbTransportState,
    mmio: &mut M,
    dma: &mut D,
    clock: &dyn NanoClock,
    codec: u8,
    afg: u8,
    target: u32,
) {
    let start = clock.now_ns();
    while clock.now_ns().saturating_sub(start) < AFG_POWER_TIMEOUT_NS {
        let mut session = verbs.session(mmio, dma, clock);
        match session.send_verb(HdaVerb::cmd12(codec, afg, VERB_GET_POWER_STATE, 0)) {
            Some(state) if ((state >> 4) & 0x0F) == target => return,
            Some(_) => {}
            None => return,
        }
    }
}

fn wait_for_mask<M: HdaMmio>(
    mmio: &M,
    reg: usize,
    width: MmioWidth,
    mask: u32,
    expected: u32,
    clock: &dyn NanoClock,
    timeout_ns: u64,
) -> Option<()> {
    let start = clock.now_ns();
    for _ in 0..MAX_POLL_ITERS {
        let val = mmio.read(reg, width).ok()?;
        if (val & mask) == expected {
            return Some(());
        }
        if clock.now_ns().saturating_sub(start) >= timeout_ns {
            break;
        }
    }
    None
}
