//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap Broadcom VideoCore IV (`BCM2835` /
//! `BCM2837`) HDMI Audio (`MAI` + IEC 60958 + cyclic ping-pong SoC DMA) driver.
//!
//! Streams `48 kHz` 16-bit stereo PCM from any [`badger_abi::AudioSource`] over the VideoCore IV
//! Multichannel Audio Interconnect (`HD` @ `0x2080_8000`, `HDMI` @ `0x2090_2000`) using a
//! hardware-paced cyclic two-buffer DMA ring (`DREQ 17` → `0x7e80_8020`).
//!
//! Follows Elegant Objects & `R15` principles:
//! - Hardware register I/O is abstracted behind [`RpiMmioBus`].
//! - Static DMA ring memory & cache maintenance live behind the narrow 5-method
//!   [`HdmiAudioDmaRing`] contract implemented by the thin platform bridge.
//! - Audio mixing uses a tiny `64`-frame stack chunk (`256 B`) with zero heap allocation.

use core::fmt;
use core::hint::spin_loop;

use badger_abi::{AudioSource, SilentAudio, AUDIO_SAMPLE_RATE_HZ};

use crate::dma::{reg as dma_reg, DmaChannelId, DmaControlBlock, Dreq, TransferMode};
use crate::mmio::RpiMmioBus;

/// Default BCM2835 HDMI State Machine (`HSM`) clock frequency configured by `start.elf` (`Hz`).
pub const DEFAULT_BCM2835_HSM_CLOCK_HZ: u32 = 163_682_864;

/// Default 720p60 (`hdmi_group=1, hdmi_mode=4`) HDMI pixel clock frequency (`74.25 MHz`).
pub const DEFAULT_720P60_PIXEL_CLOCK_HZ: u32 = 74_250_000;

/// Standard HDMI Audio Clock Regeneration (`ACR`) `N` parameter for `48 kHz` audio.
pub const HDMI_ACR_N_48KHZ: u32 = 6_144;

/// IEC 60958 channel-status block length in stereo frames (`192` frames = `24` bytes).
pub const IEC958_BLOCK_FRAMES: usize = 192;

/// Number of cyclic DMA ring segments (`4 × 16 ms = 64 ms` hardware ring, driven by 16 ms DMA
/// completion IRQs).
pub const HDMI_AUDIO_RING_SEGMENTS: usize = 4;

/// Number of stereo frames per cyclic DMA ring segment (`4 × 192 = 768` frames = `16 ms` at
/// `48 kHz`, an exact multiple of the 192-frame IEC 60958 block).
pub const HDMI_AUDIO_HALF_FRAMES: usize = IEC958_BLOCK_FRAMES * 4;

/// Number of 32-bit IEC 60958 subframe words per ping-pong DMA half-buffer (`3072` words).
pub const HDMI_AUDIO_HALF_WORDS: usize = HDMI_AUDIO_HALF_FRAMES * 2;

/// Byte size of one ping-pong DMA half-buffer (`12_288` bytes).
pub const HDMI_AUDIO_HALF_BYTES: u32 = (HDMI_AUDIO_HALF_WORDS * 4) as u32;

/// Stack chunk size in stereo frames when pulling from [`AudioSource`] (`256 B` on stack).
const MIX_CHUNK_FRAMES: usize = 64;

/// Maximum poll iterations when waiting for RAM-packet status transitions.
const RAM_PACKET_POLL_BUDGET: u32 = 10_000;

/// VideoCore IV `HD` (`0x2080_8000`) & `HDMI` (`0x2090_2000`) register offsets and bitfields.
pub mod reg {
    /// `HD` block MMIO aperture size in bytes (`0x100`).
    pub const HD_MMIO_SPAN: usize = 0x100;
    /// `HDMI` core block MMIO aperture size in bytes (`0x600`, covers RAM packets up to `0x520`).
    pub const HDMI_MMIO_SPAN: usize = 0x600;

    // --- HD block registers (relative to `vc4_hd_base`) ---

    /// MAI control & status register (`HD + 0x0014`).
    pub const HD_MAI_CTL: usize = 0x0014;
    /// MAI FIFO DMA/panic threshold register (`HD + 0x0018`).
    pub const HD_MAI_THR: usize = 0x0018;
    /// MAI audio format & sample rate register (`HD + 0x001c`).
    pub const HD_MAI_FMT: usize = 0x001c;
    /// MAI audio data FIFO port (`HD + 0x0020`, DMA bus address `0x7e80_8020`).
    pub const HD_MAI_DATA: usize = 0x0020;
    /// MAI sample clock rational divider (`HD + 0x002c`).
    pub const HD_MAI_SMP: usize = 0x002c;

    /// `HD_MAI_CTL` bit 0: Single-shot MAI reset.
    pub const MAI_CTL_RESET: u32 = 1 << 0;
    /// `HD_MAI_CTL` bit 1: FIFO full/overflow error (write 1 to clear).
    pub const MAI_CTL_ERRORF: u32 = 1 << 1;
    /// `HD_MAI_CTL` bit 2: FIFO empty/underflow error (write 1 to clear).
    pub const MAI_CTL_ERRORE: u32 = 1 << 2;
    /// `HD_MAI_CTL` bit 3: Enable MAI audio stream.
    pub const MAI_CTL_ENABLE: u32 = 1 << 3;
    /// `HD_MAI_CTL` bits `[7:4]`: Channel count shift (`2 << 4` for stereo).
    pub const MAI_CTL_CHNUM_SHIFT: u32 = 4;
    /// `HD_MAI_CTL` bit 9: Flush MAI FIFO.
    pub const MAI_CTL_FLUSH: u32 = 1 << 9;
    /// `HD_MAI_CTL` bit 12: Wait for whole sample before transmitting (`WHOLSMP`).
    pub const MAI_CTL_WHOLSMP: u32 = 1 << 12;
    /// `HD_MAI_CTL` bit 13: Channel align on overflow (`CHALIGN`).
    pub const MAI_CTL_CHALIGN: u32 = 1 << 13;

    /// `HD_MAI_THR`: panic high/low = 16, DREQ high/low = 16 (`0x1010_1010`).
    pub const MAI_THR_DEFAULT: u32 = (0x10 << 24) | (0x10 << 16) | (0x10 << 8) | 0x10;

    /// `HD_MAI_FMT`: PCM (`2 << 16`) at `48 kHz` (`9 << 8`).
    pub const MAI_FMT_PCM_48KHZ: u32 = (2 << 16) | (9 << 8);

    /// `HD_MAI_SMP` maximum `N` numerator (`24`-bit field `[31:8]`).
    pub const MAI_SMP_MAX_N: u32 = 0x00ff_ffff;
    /// `HD_MAI_SMP` maximum `M` denominator (`8`-bit `M - 1` field `[7:0]` → `1..=256`).
    pub const MAI_SMP_MAX_M: u32 = 0x100;

    // --- HDMI core registers (relative to `vc4_hdmi_base`) ---

    /// MAI-to-HDMI channel routing map (`HDMI + 0x0090`).
    pub const HDMI_MAI_CHANNEL_MAP: usize = 0x0090;
    /// MAI bus format & channel mask configuration (`HDMI + 0x0094`).
    pub const HDMI_MAI_CONFIG: usize = 0x0094;
    /// Audio sample packet configuration (`HDMI + 0x009c`).
    pub const HDMI_AUDIO_PACKET_CONFIG: usize = 0x009c;
    /// RAM InfoFrame packet enable mask (`HDMI + 0x00a0`).
    pub const HDMI_RAM_PACKET_CONFIG: usize = 0x00a0;
    /// RAM InfoFrame packet active status (`HDMI + 0x00a4`).
    pub const HDMI_RAM_PACKET_STATUS: usize = 0x00a4;
    /// Audio Clock Regeneration (`CRP`) configuration (`HDMI + 0x00a8`).
    pub const HDMI_CRP_CFG: usize = 0x00a8;
    /// Clock Time Stamp 0 (`HDMI + 0x00ac`).
    pub const HDMI_CTS_0: usize = 0x00ac;
    /// Clock Time Stamp 1 (`HDMI + 0x00b0`).
    pub const HDMI_CTS_1: usize = 0x00b0;
    /// RAM packet table base offset (`HDMI + 0x0400`).
    pub const HDMI_RAM_PACKET_START: usize = 0x0400;
    /// Byte stride between adjacent RAM packet slots (`0x24` = 9 × `u32`).
    pub const HDMI_RAM_PACKET_STRIDE: usize = 0x24;
    /// RAM packet slot index for CEA-861 Audio InfoFrame (`4`).
    pub const HDMI_AUDIO_INFOFRAME_SLOT: usize = 4;

    /// `HDMI_MAI_CHANNEL_MAP`: stereo mapping (ch0 → 0, ch1 → 1).
    pub const MAI_CHANNEL_MAP_STEREO: u32 = 1 << 3;
    /// `HDMI_MAI_CONFIG`: `FORMAT_REVERSE` (`BIT(27)`) | `BIT_REVERSE` (`BIT(26)`) | 2-ch mask (`0x3`).
    pub const MAI_CONFIG_STEREO_IEC958: u32 = (1 << 27) | (1 << 26) | 0x03;
    /// `HDMI_AUDIO_PACKET_CONFIG`: zero on flat (`BIT(29)`) | zero on inactive (`BIT(24)`) |
    /// `B_FRAME_IDENTIFIER = 0xf` (`[13:10]`) | `CEA_MASK = 0x03` (`[7:0]`).
    pub const AUDIO_PACKET_CONFIG_STEREO: u32 = (1 << 29) | (1 << 24) | (0x0f << 10) | 0x03;
    /// `HDMI_RAM_PACKET_CONFIG` master enable bit (`BIT(16)`).
    pub const RAM_PACKET_ENABLE: u32 = 1 << 16;
    /// `HDMI_CRP_CFG` external CTS enable bit (`BIT(24)`).
    pub const CRP_CFG_EXTERNAL_CTS_EN: u32 = 1 << 24;
}

/// Typed failure returned by [`BcmHdmiAudio`] initialization.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HdmiAudioFault {
    /// Pixel clock or HSM clock frequency is zero.
    InvalidClockRate,
    /// DMA control block or buffer bus address violates 32-byte alignment or is zero.
    MisalignedDmaRing,
}

impl fmt::Display for HdmiAudioFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidClockRate => f.write_str("invalid HDMI pixel or HSM clock rate"),
            Self::MisalignedDmaRing => {
                f.write_str("HDMI audio DMA ring address is zero or misaligned")
            }
        }
    }
}

/// Immutable clock configuration for [`BcmHdmiAudio`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HdmiAudioConfig {
    channel: DmaChannelId,
    mai_data_bus_addr: u32,
    pixel_clock_hz: u32,
    hsm_clock_hz: u32,
}

impl HdmiAudioConfig {
    /// Primary code-free constructor binding DMA channel, MAI FIFO bus address, and clocks.
    #[must_use]
    pub const fn new(
        channel: DmaChannelId,
        mai_data_bus_addr: u32,
        pixel_clock_hz: u32,
        hsm_clock_hz: u32,
    ) -> Self {
        Self {
            channel,
            mai_data_bus_addr,
            pixel_clock_hz,
            hsm_clock_hz,
        }
    }

    /// Standard BCM2835 Pi Zero configuration using DMA channel `channel` and `start.elf`'s
    /// default `163.68 MHz` HSM clock.
    #[must_use]
    pub const fn bcm2835_default(channel: DmaChannelId, pixel_clock_hz: u32) -> Self {
        Self::new(
            channel,
            0x7e80_8020,
            pixel_clock_hz,
            DEFAULT_BCM2835_HSM_CLOCK_HZ,
        )
    }

    /// Assigned SoC DMA channel.
    #[must_use]
    pub const fn channel(self) -> DmaChannelId {
        self.channel
    }

    /// VideoCore bus address of `HD_MAI_DATA` (`0x7e80_8020`).
    #[must_use]
    pub const fn mai_data_bus_addr(self) -> u32 {
        self.mai_data_bus_addr
    }

    /// Active HDMI pixel clock (`Hz`).
    #[must_use]
    pub const fn pixel_clock_hz(self) -> u32 {
        self.pixel_clock_hz
    }

    /// Active HDMI State Machine (`HSM`) clock (`Hz`).
    #[must_use]
    pub const fn hsm_clock_hz(self) -> u32 {
        self.hsm_clock_hz
    }

    /// Computes the HDMI Audio Clock Regeneration `CTS` value for `48 kHz` (`N = 6144`):
    /// `CTS = (pixel_clock_hz * N) / (128 * 48_000)` (`74_250` for 720p60 `74.25 MHz`).
    #[must_use]
    pub const fn cts_48khz(self) -> u32 {
        let denom = 128u64 * (AUDIO_SAMPLE_RATE_HZ as u64);
        (((self.pixel_clock_hz as u64) * (HDMI_ACR_N_48KHZ as u64)) / denom) as u32
    }

    /// Computes the `HD_MAI_SMP` register word `(N << 8) | ((M - 1) & 0xFF)` approximating
    /// `hsm_clock_hz / 48_000`.
    #[must_use]
    pub const fn mai_smp_reg(self) -> u32 {
        let (n, m) = rational_best_approximation(
            self.hsm_clock_hz as u64,
            AUDIO_SAMPLE_RATE_HZ as u64,
            reg::MAI_SMP_MAX_N,
            reg::MAI_SMP_MAX_M,
        );
        let m_field = m.saturating_sub(1) & 0xff;
        (n << 8) | m_field
    }
}

/// Narrow platform DMA ring contract (`5` methods) isolating static ring storage and CPU D-cache
/// maintenance from the `#![forbid(unsafe_code)]` [`BcmHdmiAudio`] driver.
pub trait HdmiAudioDmaRing {
    /// VideoCore bus address of ping-pong DMA control block `half` (`0` or `1`, 32-byte aligned).
    fn cb_bus_addr(&self, half: usize) -> u32;

    /// VideoCore bus address of ping-pong IEC 60958 sample buffer `half` (`0` or `1`).
    fn buf_bus_addr(&self, half: usize) -> u32;

    /// Writes a 32-byte [`DmaControlBlock`] into slot `half` and cleans D-cache lines.
    fn write_cb(&mut self, half: usize, cb: DmaControlBlock);

    /// Copies encoded 32-bit IEC 60958 words into half-buffer `half` starting at `offset_words`.
    fn write_half_words(&mut self, half: usize, offset_words: usize, words: &[u32]);

    /// Cleans CPU D-cache lines for half-buffer `half` so the BCM2835 DMA engine observes fresh
    /// audio samples.
    fn commit_half(&mut self, half: usize);
}

/// Pure-integer IEC 60958 (`IEC958_SUBFRAME_LE`) stereo encoder for `48 kHz` 16-bit Consumer PCM.
///
/// Tracks the rolling 192-frame channel-status cycle across continuous ping-pong refills so every
/// subframe carries valid B-frame synchronization (`0xF` on frame `0`), channel status (`C`), and
/// even parity (`P`).
#[derive(Clone, Copy, Debug)]
pub struct Iec958Encoder {
    frame_in_block: usize,
}

/// 24-byte (`192`-bit) IEC 60958 Consumer Channel Status block for `48 kHz`, 16-bit linear PCM:
/// - Byte 0 (`0x04`): Consumer use, linear PCM, copy permitted, no pre-emphasis.
/// - Byte 3 (`0x02`): `48 kHz` sampling frequency (`0b0010`), normal clock accuracy.
/// - Byte 4 (`0x02`): 16-bit word length (`max 20-bit`, `16-bit` sample = `0b0010`).
const CONSUMER_CS_48KHZ_16BIT: [u8; 24] = [
    0x04, 0x00, 0x00, 0x02, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
];

impl Iec958Encoder {
    /// Creates a new encoder aligned to frame `0` of the 192-frame IEC 60958 block.
    #[must_use]
    pub const fn new() -> Self {
        Self { frame_in_block: 0 }
    }

    /// Resets the channel-status frame counter back to frame `0`.
    pub fn reset(&mut self) {
        self.frame_in_block = 0;
    }

    /// Encodes one stereo 16-bit PCM frame `[left, right]` into two 32-bit `IEC958_SUBFRAME_LE`
    /// words `[left_word, right_word]` and advances the 192-frame channel-status counter.
    #[must_use]
    pub fn encode_stereo(&mut self, left: i16, right: i16) -> [u32; 2] {
        let idx = self.frame_in_block;
        let cs_bit = u32::from((CONSUMER_CS_48KHZ_16BIT[idx >> 3] >> (idx & 7)) & 1);
        let b_preamble = if idx == 0 { 0x0fu32 } else { 0x00u32 };

        let l_word = Self::encode_subframe(left, cs_bit, b_preamble);
        let r_word = Self::encode_subframe(right, cs_bit, 0x00);

        self.frame_in_block = if idx + 1 >= IEC958_BLOCK_FRAMES {
            0
        } else {
            idx + 1
        };

        [l_word, r_word]
    }

    /// Encodes one 16-bit signed PCM sample into a 32-bit `IEC958_SUBFRAME_LE` word:
    /// bits `[3:0]` preamble, `[27:12]` sample, `28` validity (`0`), `29` user (`0`),
    /// `30` channel status, `31` even parity over `[30:4]`.
    #[must_use]
    const fn encode_subframe(sample: i16, cs_bit: u32, preamble: u32) -> u32 {
        let body = ((sample as u16 as u32) << 12) | ((cs_bit & 1) << 30);
        let parity = (body.count_ones() & 1) << 31;
        (preamble & 0x0f) | body | parity
    }
}

impl Default for Iec958Encoder {
    fn default() -> Self {
        Self::new()
    }
}

/// Pure-integer continued-fraction rational approximation matching Linux `rational_best_approximation`
/// for computing `(N, M)` in `HD_MAI_SMP` (`hsm_clock_hz / sample_rate_hz ≈ N / M`).
#[must_use]
const fn rational_best_approximation(
    given_numerator: u64,
    given_denominator: u64,
    max_numerator: u32,
    max_denominator: u32,
) -> (u32, u32) {
    if given_numerator == 0 || given_denominator == 0 || max_numerator == 0 || max_denominator == 0
    {
        return (1, 1);
    }
    let mut n = given_numerator;
    let mut d = given_denominator;
    let mut n0: u64 = 0;
    let mut d1: u64 = 0;
    let mut n1: u64 = 1;
    let mut d0: u64 = 1;
    let max_n = max_numerator as u64;
    let max_d = max_denominator as u64;

    loop {
        if d == 0 {
            break;
        }
        let a = n / d;
        let rem = n % d;
        let n2 = n0 + a * n1;
        let d2 = d0 + a * d1;

        if n2 > max_n || d2 > max_d {
            let mut k = a;
            if let Some(kn) = (max_n - n0).checked_div(n1) {
                if kn < k {
                    k = kn;
                }
            }
            if let Some(kd) = (max_d - d0).checked_div(d1) {
                if kd < k {
                    k = kd;
                }
            }
            // Compare semiconvergent `(n0 + k*n1)/(d0 + k*d1)` vs `n1/d1` when `2*k >= a`.
            if k * 2 >= a && (k * 2 > a || d1 == 0) {
                n1 = n0 + k * n1;
                d1 = d0 + k * d1;
            }
            break;
        }

        n0 = n1;
        n1 = n2;
        d0 = d1;
        d1 = d2;
        n = d;
        d = rem;
    }

    let best_n = if n1 == 0 { 1 } else { n1 as u32 };
    let best_d = if d1 == 0 { 1 } else { d1 as u32 };
    (best_n, best_d)
}

/// Builds the 9-word (`0x24`-byte) VideoCore IV HDMI RAM packet payload for a CEA-861 2-channel
/// Audio InfoFrame (`type = 0x84`, `version = 0x01`, `length = 0x0a`, `CC = 2ch`, `CA = FL/FR`).
#[must_use]
const fn build_audio_infoframe_words() -> [u32; 9] {
    let hb0: u8 = 0x84; // Audio InfoFrame packet type
    let hb1: u8 = 0x01; // Version 1
    let hb2: u8 = 0x0a; // Length = 10 payload bytes
    let pb1: u8 = 0x01; // CT = 0 (stream header), CC = 1 (2 channels)
    let pb0: u8 = 0u8.wrapping_sub(hb0.wrapping_add(hb1).wrapping_add(hb2).wrapping_add(pb1));

    let w0 = (hb0 as u32) | ((hb1 as u32) << 8) | ((hb2 as u32) << 16);
    let w1 = (pb0 as u32) | ((pb1 as u32) << 8);
    [w0, w1, 0, 0, 0, 0, 0, 0, 0]
}

/// Running `HD_MAI_CTL` word (stereo 2-channel, whole-sample sync, channel align, enabled).
const MAI_CTL_RUNNING: u32 = (2u32 << reg::MAI_CTL_CHNUM_SHIFT)
    | reg::MAI_CTL_WHOLSMP
    | reg::MAI_CTL_CHALIGN
    | reg::MAI_CTL_ENABLE;

/// Running BCM2835 DMA `CS` word (wait for outstanding writes, max panic priority, audio priority,
/// channel active).
const DMA_CS_RUNNING: u32 = (1 << 28) | (0x0f << 20) | (0x07 << 16) | dma_reg::CS_ACTIVE;

/// Active VideoCore IV (`BCM2835` / `BCM2837`) HDMI Audio output driver pumping `48 kHz` 16-bit
/// stereo PCM from any [`AudioSource`] through a cyclic 4-segment DMA ring.
pub struct BcmHdmiAudio<HD, HDMI, DMA, R> {
    hd: HD,
    hdmi: HDMI,
    dma: DMA,
    ring: R,
    config: HdmiAudioConfig,
    encoder: Iec958Encoder,
    last_hw_seg: usize,
}

impl<HD: RpiMmioBus, HDMI: RpiMmioBus, DMA: RpiMmioBus, R: HdmiAudioDmaRing>
    BcmHdmiAudio<HD, HDMI, DMA, R>
{
    /// Initializes the VideoCore IV HDMI Audio InfoFrame, Clock Regeneration (`N=6144` / `CTS`),
    /// MAI sample clock & formatting registers, pre-fills both ping-pong DMA buffers with IEC 60958
    /// silence, starts the cyclic DMA channel, and enables MAI transmission.
    pub fn start(
        mut hd: HD,
        mut hdmi: HDMI,
        mut dma: DMA,
        mut ring: R,
        config: HdmiAudioConfig,
    ) -> Result<Self, HdmiAudioFault> {
        if config.pixel_clock_hz == 0 || config.hsm_clock_hz == 0 {
            return Err(HdmiAudioFault::InvalidClockRate);
        }
        let mut cb_addrs = [0u32; HDMI_AUDIO_RING_SEGMENTS];
        let mut buf_addrs = [0u32; HDMI_AUDIO_RING_SEGMENTS];
        for seg in 0..HDMI_AUDIO_RING_SEGMENTS {
            let cb = ring.cb_bus_addr(seg);
            let buf = ring.buf_bus_addr(seg);
            if cb == 0 || buf == 0 || (cb & 0x1f) != 0 {
                return Err(HdmiAudioFault::MisalignedDmaRing);
            }
            cb_addrs[seg] = cb;
            buf_addrs[seg] = buf;
        }

        // 1. Reset & flush MAI while stopping any previous stream.
        hd.write_u32(
            reg::HD_MAI_CTL,
            reg::MAI_CTL_RESET | reg::MAI_CTL_FLUSH | reg::MAI_CTL_ERRORF | reg::MAI_CTL_ERRORE,
        );

        // 2. Program CEA-861 2-channel Audio InfoFrame into HDMI RAM Packet slot 4.
        write_audio_infoframe(&mut hdmi);

        // 3. Configure HDMI Audio Clock Regeneration (N = 6144, CTS from pixel clock).
        let cts = config.cts_48khz();
        hdmi.write_u32(
            reg::HDMI_CRP_CFG,
            reg::CRP_CFG_EXTERNAL_CTS_EN | HDMI_ACR_N_48KHZ,
        );
        hdmi.write_u32(reg::HDMI_CTS_0, cts);
        hdmi.write_u32(reg::HDMI_CTS_1, cts);

        // 4. Configure MAI sample clock (HSM / 48 kHz), FIFO thresholds, format, routing, and
        //    HDMI audio packet framing.
        hd.write_u32(reg::HD_MAI_SMP, config.mai_smp_reg());
        hd.write_u32(reg::HD_MAI_THR, reg::MAI_THR_DEFAULT);
        hd.write_u32(reg::HD_MAI_FMT, reg::MAI_FMT_PCM_48KHZ);

        hdmi.write_u32(reg::HDMI_MAI_CHANNEL_MAP, reg::MAI_CHANNEL_MAP_STEREO);
        hdmi.write_u32(reg::HDMI_MAI_CONFIG, reg::MAI_CONFIG_STEREO_IEC958);
        hdmi.write_u32(
            reg::HDMI_AUDIO_PACKET_CONFIG,
            reg::AUDIO_PACKET_CONFIG_STEREO,
        );

        // 5. Pre-fill all cyclic ring segments with valid IEC 60958 silence.
        let mut encoder = Iec958Encoder::new();
        let mut silence = SilentAudio::new();
        for seg in 0..HDMI_AUDIO_RING_SEGMENTS {
            fill_segment(&mut ring, seg, &mut silence, &mut encoder);
        }

        // 6. Build cyclic 4-block DMA chain (CB0 → CB1 → CB2 → CB3 → CB0) paced by DREQ 17 with
        //    per-segment completion interrupts (`TI_INTEN`) for IRQ-driven refill.
        let ti = TransferMode::MemoryToPeripheral(Dreq::HdmiAudio).ti_word() | dma_reg::TI_INTEN;
        for (seg, &source_ad) in buf_addrs.iter().enumerate() {
            let next_seg = (seg + 1) % HDMI_AUDIO_RING_SEGMENTS;
            let cb = DmaControlBlock {
                ti,
                source_ad,
                dest_ad: config.mai_data_bus_addr,
                txfr_len: HDMI_AUDIO_HALF_BYTES,
                stride: 0,
                nextconbk: cb_addrs[next_seg],
                reserved: [0, 0],
            };
            ring.write_cb(seg, cb);
        }
        let cb0_bus = cb_addrs[0];

        // 7. Enable & reset the assigned SoC DMA channel, wait for reset completion, then launch
        //    the cyclic ring at CB0 with high AXI priority and outstanding-write waiting.
        let ch_base = config.channel.reg_base();
        let enable_mask = dma.read_u32(dma_reg::ENABLE);
        dma.write_u32(
            dma_reg::ENABLE,
            enable_mask | (1u32 << config.channel.index()),
        );
        dma.write_u32(ch_base + dma_reg::CS, dma_reg::CS_RESET);
        for _ in 0..RAM_PACKET_POLL_BUDGET {
            if (dma.read_u32(ch_base + dma_reg::CS) & dma_reg::CS_RESET) == 0 {
                break;
            }
            spin_loop();
        }
        dma.write_u32(ch_base + dma_reg::CS, dma_reg::CS_END | dma_reg::CS_INT);
        dma.write_u32(ch_base + dma_reg::CONBLK_AD, cb0_bus);
        dma.write_u32(ch_base + dma_reg::CS, DMA_CS_RUNNING);

        // 8. Enable MAI streaming (2 channels, whole-sample sync, channel align).
        hd.write_u32(
            reg::HD_MAI_CTL,
            MAI_CTL_RUNNING | reg::MAI_CTL_ERRORF | reg::MAI_CTL_ERRORE,
        );

        Ok(Self {
            hd,
            hdmi,
            dma,
            ring,
            config,
            encoder,
            last_hw_seg: 0,
        })
    }

    /// Active [`HdmiAudioConfig`].
    #[must_use]
    pub const fn config(&self) -> HdmiAudioConfig {
        self.config
    }

    /// BCM2835 GPU IRQ line (`ENABLE_IRQS_1` bit `16..=26`) for this DMA channel (e.g. `21` for
    /// DMA channel `5`).
    #[must_use]
    pub const fn dma_irq_number(&self) -> u32 {
        16 + self.config.channel.index() as u32
    }

    /// Interrupt handler entry point: acknowledges `CS_INT` (preserving `CS_ACTIVE` and DMA
    /// priorities) and immediately refills every completed ring segment from `source`.
    pub fn service_irq(&mut self, source: &mut dyn AudioSource) -> usize {
        let ch_base = self.config.channel.reg_base();
        let cs = self.dma.read_u32(ch_base + dma_reg::CS);
        if (cs & dma_reg::CS_INT) == 0 {
            return 0;
        }
        self.dma.write_u32(
            ch_base + dma_reg::CS,
            DMA_CS_RUNNING | dma_reg::CS_INT | dma_reg::CS_END,
        );
        self.pump(source)
    }

    /// Non-blocking cyclic ring pump.
    ///
    /// Inspects the hardware DMA channel's `CONBLK_AD` register. Whenever the DMA engine has
    /// advanced past one or more `16 ms` ring segments, refills every newly completed segment in
    /// order with fresh stereo frames from `source` and returns the total frames refilled.
    pub fn pump(&mut self, source: &mut dyn AudioSource) -> usize {
        let conblk = self
            .dma
            .read_u32(self.config.channel.reg_base() + dma_reg::CONBLK_AD);
        let Some(hw_seg) =
            (0..HDMI_AUDIO_RING_SEGMENTS).find(|&s| conblk == self.ring.cb_bus_addr(s))
        else {
            return 0;
        };

        if hw_seg == self.last_hw_seg {
            return 0;
        }

        let mut refilled_frames = 0usize;
        while self.last_hw_seg != hw_seg {
            let refill_seg = self.last_hw_seg;
            self.last_hw_seg = (self.last_hw_seg + 1) % HDMI_AUDIO_RING_SEGMENTS;
            fill_segment(&mut self.ring, refill_seg, source, &mut self.encoder);
            refilled_frames += HDMI_AUDIO_HALF_FRAMES;
        }

        // Clear any transient FIFO underflow/overflow status flags without interrupting playback.
        let status = self.hd.read_u32(reg::HD_MAI_CTL);
        if (status & (reg::MAI_CTL_ERRORF | reg::MAI_CTL_ERRORE)) != 0 {
            self.hd.write_u32(
                reg::HD_MAI_CTL,
                MAI_CTL_RUNNING | reg::MAI_CTL_ERRORF | reg::MAI_CTL_ERRORE,
            );
        }

        refilled_frames
    }

    /// Cleanly stops MAI playback, flushes the FIFO, and aborts/resets the DMA channel (used
    /// during hardware `POWER OFF` / DMA quarantine).
    pub fn stop(&mut self) {
        self.hd.write_u32(
            reg::HD_MAI_CTL,
            reg::MAI_CTL_RESET | reg::MAI_CTL_FLUSH | reg::MAI_CTL_ERRORF | reg::MAI_CTL_ERRORE,
        );
        let ch_base = self.config.channel.reg_base();
        self.dma.write_u32(ch_base + dma_reg::CS, dma_reg::CS_ABORT);
        self.dma.write_u32(ch_base + dma_reg::CONBLK_AD, 0);
        self.dma.write_u32(ch_base + dma_reg::CS, dma_reg::CS_RESET);
        let _ = self.hdmi.read_u32(reg::HDMI_RAM_PACKET_STATUS);
    }
}

/// Programs CEA-861 Audio InfoFrame into HDMI RAM Packet slot 4 using the hardware disable →
/// wait-inactive → write-9-words → enable sequence.
fn write_audio_infoframe<HDMI: RpiMmioBus>(hdmi: &mut HDMI) {
    let slot_bit = 1u32 << reg::HDMI_AUDIO_INFOFRAME_SLOT;
    let cfg = hdmi.read_u32(reg::HDMI_RAM_PACKET_CONFIG);
    hdmi.write_u32(
        reg::HDMI_RAM_PACKET_CONFIG,
        (cfg & !slot_bit) | reg::RAM_PACKET_ENABLE,
    );

    for _ in 0..RAM_PACKET_POLL_BUDGET {
        if (hdmi.read_u32(reg::HDMI_RAM_PACKET_STATUS) & slot_bit) == 0 {
            break;
        }
        spin_loop();
    }

    let base =
        reg::HDMI_RAM_PACKET_START + reg::HDMI_AUDIO_INFOFRAME_SLOT * reg::HDMI_RAM_PACKET_STRIDE;
    let words = build_audio_infoframe_words();
    for (idx, word) in words.iter().enumerate() {
        hdmi.write_u32(base + idx * 4, *word);
    }

    let cfg_after = hdmi.read_u32(reg::HDMI_RAM_PACKET_CONFIG);
    hdmi.write_u32(
        reg::HDMI_RAM_PACKET_CONFIG,
        cfg_after | reg::RAM_PACKET_ENABLE | slot_bit,
    );
}

fn fill_segment<R: HdmiAudioDmaRing>(
    ring: &mut R,
    segment: usize,
    source: &mut dyn AudioSource,
    encoder: &mut Iec958Encoder,
) {
    let mut pcm = [[0i16; 2]; MIX_CHUNK_FRAMES];
    let mut encoded = [0u32; MIX_CHUNK_FRAMES * 2];
    let mut frame_offset = 0usize;
    while frame_offset < HDMI_AUDIO_HALF_FRAMES {
        source.mix_stereo_i16(&mut pcm);
        for (i, &[l, r]) in pcm.iter().enumerate() {
            let pair = encoder.encode_stereo(l, r);
            encoded[i * 2] = pair[0];
            encoded[i * 2 + 1] = pair[1];
        }
        ring.write_half_words(segment, frame_offset * 2, &encoded);
        frame_offset += MIX_CHUNK_FRAMES;
    }
    ring.commit_half(segment);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mmio::FakeMmioBus;

    struct FakeHdmiAudioRing {
        cbs: [Option<DmaControlBlock>; HDMI_AUDIO_RING_SEGMENTS],
        halves: [[u32; HDMI_AUDIO_HALF_WORDS]; HDMI_AUDIO_RING_SEGMENTS],
        commits: [usize; HDMI_AUDIO_RING_SEGMENTS],
    }

    impl FakeHdmiAudioRing {
        fn new() -> Self {
            Self {
                cbs: [None; HDMI_AUDIO_RING_SEGMENTS],
                halves: [[0; HDMI_AUDIO_HALF_WORDS]; HDMI_AUDIO_RING_SEGMENTS],
                commits: [0; HDMI_AUDIO_RING_SEGMENTS],
            }
        }
    }

    impl HdmiAudioDmaRing for FakeHdmiAudioRing {
        fn cb_bus_addr(&self, half: usize) -> u32 {
            0x4100_0000 + (half as u32) * 0x20
        }

        fn buf_bus_addr(&self, half: usize) -> u32 {
            0x4100_1000 + (half as u32) * HDMI_AUDIO_HALF_BYTES
        }

        fn write_cb(&mut self, half: usize, cb: DmaControlBlock) {
            self.cbs[half] = Some(cb);
        }

        fn write_half_words(&mut self, half: usize, offset_words: usize, words: &[u32]) {
            self.halves[half][offset_words..offset_words + words.len()].copy_from_slice(words);
        }

        fn commit_half(&mut self, half: usize) {
            self.commits[half] += 1;
        }
    }

    struct ConstantToneSource(i16);

    impl AudioSource for ConstantToneSource {
        fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
            for frame in out.iter_mut() {
                frame[0] = self.0;
                frame[1] = -self.0;
            }
        }
    }

    #[test]
    fn iec958_subframe_encodes_sample_preamble_cs_and_even_parity() {
        let mut enc = Iec958Encoder::new();
        let [l0, r0] = enc.encode_stereo(0x1234, -0x1234);
        // Frame 0 left carries B-frame preamble `0xF`; right carries `0x0`.
        assert_eq!(l0 & 0x0f, 0x0f);
        assert_eq!(r0 & 0x0f, 0x00);
        // Sample is placed in bits [27:12].
        assert_eq!((l0 >> 12) & 0xffff, 0x1234);
        // Even parity across bits [31:4].
        assert_eq!((l0 & 0xffff_fff0).count_ones() % 2, 0);
        assert_eq!((r0 & 0xffff_fff0).count_ones() % 2, 0);

        // Frame 2 (byte 0 bit 2 of CONSUMER_CS_48KHZ_16BIT = 0x04) sets C bit (bit 30).
        let _ = enc.encode_stereo(0, 0); // frame 1
        let [l2, r2] = enc.encode_stereo(0, 0); // frame 2
        assert_eq!(l2 & 0x0f, 0x00);
        assert_eq!((l2 >> 30) & 1, 1);
        assert_eq!((r2 >> 30) & 1, 1);
        assert_eq!((l2 & 0xffff_fff0).count_ones() % 2, 0);

        // Advance to complete 192-frame cycle and verify wrap back to frame 0 B-frame.
        for _ in 3..IEC958_BLOCK_FRAMES {
            let _ = enc.encode_stereo(0, 0);
        }
        let [l_wrap, _] = enc.encode_stereo(0, 0);
        assert_eq!(l_wrap & 0x0f, 0x0f);
    }

    #[test]
    fn clock_math_matches_720p60_and_bcm2835_hsm_48khz() {
        let ch = DmaChannelId::new(5).expect("channel 5");
        let cfg = HdmiAudioConfig::bcm2835_default(ch, DEFAULT_720P60_PIXEL_CLOCK_HZ);
        assert_eq!(cfg.cts_48khz(), 74_250);

        let smp = cfg.mai_smp_reg();
        let n = (smp >> 8) as u64;
        let m = ((smp & 0xff) + 1) as u64;
        // Reconstructed sample rate = hsm * m / n must be within 1 Hz of 48_000 Hz.
        let approx_hz = (DEFAULT_BCM2835_HSM_CLOCK_HZ as u64 * m) / n;
        assert!(
            approx_hz.abs_diff(AUDIO_SAMPLE_RATE_HZ as u64) <= 1,
            "expected ~48000 Hz, got {approx_hz} (N={n}, M={m})"
        );
    }

    #[test]
    fn audio_infoframe_checksum_sums_to_zero_mod_256() {
        let words = build_audio_infoframe_words();
        let hb0 = (words[0] & 0xff) as u8;
        let hb1 = ((words[0] >> 8) & 0xff) as u8;
        let hb2 = ((words[0] >> 16) & 0xff) as u8;
        let pb0 = (words[1] & 0xff) as u8;
        let pb1 = ((words[1] >> 8) & 0xff) as u8;
        assert_eq!(hb0, 0x84);
        assert_eq!(hb1, 0x01);
        assert_eq!(hb2, 0x0a);
        assert_eq!(
            hb0.wrapping_add(hb1)
                .wrapping_add(hb2)
                .wrapping_add(pb0)
                .wrapping_add(pb1),
            0
        );
    }

    #[test]
    fn start_pump_and_stop_drive_cyclic_ping_pong_dma_and_mai_registers() {
        let hd: FakeMmioBus<64> = FakeMmioBus::new();
        let hdmi: FakeMmioBus<384> = FakeMmioBus::new();
        let dma: FakeMmioBus<1024> = FakeMmioBus::new();
        let ring = FakeHdmiAudioRing::new();
        let ch = DmaChannelId::new(5).expect("channel 5");
        let cfg = HdmiAudioConfig::bcm2835_default(ch, DEFAULT_720P60_PIXEL_CLOCK_HZ);

        let mut audio = BcmHdmiAudio::start(hd, hdmi, dma, ring, cfg).expect("HDMI audio start");

        // Verify cyclic CB0 -> CB1 -> CB2 -> CB3 -> CB0 chain, DREQ 17 pacing, and TI_INTEN.
        assert_eq!(audio.dma_irq_number(), 21);
        for seg in 0..HDMI_AUDIO_RING_SEGMENTS {
            let cb = audio.ring.cbs[seg].expect("cb");
            let next_seg = (seg + 1) % HDMI_AUDIO_RING_SEGMENTS;
            assert_eq!(cb.nextconbk, audio.ring.cb_bus_addr(next_seg));
            assert_eq!(cb.dest_ad, 0x7e80_8020);
            assert_eq!(cb.txfr_len, HDMI_AUDIO_HALF_BYTES);
            assert_eq!((cb.ti >> dma_reg::TI_PERMAP_SHIFT) & 0x1f, 17);
            assert_ne!(cb.ti & dma_reg::TI_INTEN, 0);
        }
        assert_eq!(audio.ring.commits, [1; HDMI_AUDIO_RING_SEGMENTS]);

        // Verify HDMI ACR, MAI config, and Audio InfoFrame enable.
        assert_eq!(audio.hdmi.read_u32(reg::HDMI_CTS_0), 74_250);
        assert_eq!(
            audio.hdmi.read_u32(reg::HDMI_CRP_CFG),
            reg::CRP_CFG_EXTERNAL_CTS_EN | HDMI_ACR_N_48KHZ
        );
        assert_ne!(audio.hd.read_u32(reg::HD_MAI_CTL) & reg::MAI_CTL_ENABLE, 0);

        // While DMA is still on CB0, pump is a no-op.
        let mut tone = ConstantToneSource(8_000);
        assert_eq!(audio.pump(&mut tone), 0);

        // Simulate DMA advancing to CB1: pump refills segment 0 with IEC 60958 tone samples.
        audio.dma.write_u32(
            ch.reg_base() + dma_reg::CONBLK_AD,
            audio.ring.cb_bus_addr(1),
        );
        assert_eq!(audio.pump(&mut tone), HDMI_AUDIO_HALF_FRAMES);
        assert_eq!(audio.ring.commits, [2, 1, 1, 1]);
        let sample0 = ((audio.ring.halves[0][0] >> 12) & 0xffff) as u16 as i16;
        assert_eq!(sample0, 8_000);

        // Simulate a heavy frame where DMA jumped two segments ahead (CB1 -> CB3):
        // service_irq must ignore when CS_INT is clear, then ack & refill when CS_INT is set.
        audio.dma.write_u32(
            ch.reg_base() + dma_reg::CONBLK_AD,
            audio.ring.cb_bus_addr(3),
        );
        assert_eq!(audio.service_irq(&mut tone), 0);
        audio.dma.write_u32(
            ch.reg_base() + dma_reg::CS,
            dma_reg::CS_ACTIVE | dma_reg::CS_INT,
        );
        assert_eq!(audio.service_irq(&mut tone), HDMI_AUDIO_HALF_FRAMES * 2);
        assert_eq!(audio.ring.commits, [2, 2, 2, 1]);
        assert_ne!(
            audio.dma.read_u32(ch.reg_base() + dma_reg::CS) & dma_reg::CS_ACTIVE,
            0
        );

        // Stop disables MAI and aborts/resets DMA channel.
        audio.stop();
        assert_eq!(audio.hd.read_u32(reg::HD_MAI_CTL) & reg::MAI_CTL_ENABLE, 0);
        assert_eq!(audio.dma.read_u32(ch.reg_base() + dma_reg::CONBLK_AD), 0);
    }
}
