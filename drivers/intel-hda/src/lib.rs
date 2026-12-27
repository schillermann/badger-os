//! # `badger-intel-hda`
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap Intel High Definition Audio (`HDA 1.0a`)
//! bus-master PCM audio driver for Badger OS:
//! - Hardware-blind [`MmioBus`] + [`HdaDmaPool`] separation (zero raw pointers).
//! - Standard CORB/RIRB codec verb transport with Immediate Command fallback.
//! - Automatic AFG → DAC → Mixer/Selector → Speaker/Headphone Pin topology discovery (`48 kHz`,
//!   16-bit signed stereo PCM, EAPD enable for laptop speakers).
//! - Low-latency 4-page cyclic BDL DMA ring buffer fed directly from any
//!   [`badger_abi::AudioSource`].

#![no_std]
#![forbid(unsafe_code)]

pub mod codec;
pub mod driver;
pub mod regs;

pub use codec::{CodecVerbBus, ConfiguredOutput, HdaCodec};
pub use driver::{
    FakeHdaDmaPool, HdaDmaPool, HdaFault, IntelHdaDriver, PlaybackGain, HDA_DMA_PAGES,
    PCM_FRAME_BYTES, PCM_RING_BYTES,
};
pub use regs::{
    HdaCapabilities, HdaVerb, HDA_FMT_48KHZ_16BIT_STEREO, HDA_MMIO_SPAN, OUTPUT_STREAM_TAG,
};

#[cfg(test)]
mod tests {
    use core::cell::RefCell;

    use badger_abi::{AudioSource, AudioVolume};
    use badger_dma::DmaAddress;
    use badger_x86_64::{BusFault, MmioBus};

    use super::*;
    use crate::regs::*;

    /// Deterministic simulated Intel HDA controller + Realtek-like codec (AFG -> DAC -> Mixer ->
    /// Speaker Pin) shared via `&RefCell` so `IntelHdaDriver` keeps `mmio` & `dma` strictly private.
    struct FakeHdaController {
        gcap: u32,
        gctl: u32,
        statests: u32,
        ics: u32,
        irr: u32,
        sd_ctl: u32,
        sd_lpib: u32,
        sd_cbl: u32,
        sd_lvi: u32,
        sd_fmt: u32,
        sd_bdlpl: u32,
        sd_bdlpu: u32,
        dac_fmt_seen: u16,
        pin_eapd_enabled: bool,
    }

    impl FakeHdaController {
        const fn new() -> Self {
            let gcap = (4u32 << 12) | (4u32 << 8) | 1;
            Self {
                gcap,
                gctl: 0,
                statests: 0x0001 << 16,
                ics: 0,
                irr: 0,
                sd_ctl: 0,
                sd_lpib: 0,
                sd_cbl: 0,
                sd_lvi: 0,
                sd_fmt: 0,
                sd_bdlpl: 0,
                sd_bdlpu: 0,
                dac_fmt_seen: 0,
                pin_eapd_enabled: false,
            }
        }

        fn sd0(&self) -> usize {
            HdaCapabilities::from_gcap_reg(self.gcap).output_stream0_offset()
        }

        fn handle_verb(&mut self, verb: u32) -> u32 {
            let nid = ((verb >> 20) & 0xFF) as u8;
            let verb12_id = (verb >> 8) & 0x0FFF;
            let payload8 = (verb & 0xFF) as u8;
            let verb4_id = (verb >> 16) & 0x0F;
            let payload16 = (verb & 0xFFFF) as u16;

            if verb4_id == VERB4_SET_CONVERTER_FORMAT && nid == 2 {
                self.dac_fmt_seen = payload16;
                return 0;
            }
            if verb12_id == VERB_SET_EAPD_BTL && nid == 4 && payload8 == 0x02 {
                self.pin_eapd_enabled = true;
                return 0;
            }

            match (nid, verb12_id, payload8) {
                (0, VERB_GET_PARAMETER, PARAM_SUBORDINATE_NODE_COUNT) => (1 << 16) | 1,
                (1, VERB_GET_PARAMETER, PARAM_FUNCTION_GROUP_TYPE) => u32::from(FG_TYPE_AUDIO),
                (1, VERB_GET_PARAMETER, PARAM_SUBORDINATE_NODE_COUNT) => (2 << 16) | 3,
                (1, VERB_GET_PARAMETER, PARAM_OUT_AMP_CAP) => (0x3F << 8) | 0x3F,
                (2, VERB_GET_PARAMETER, PARAM_AUDIO_WIDGET_CAP) => {
                    (u32::from(WIDGET_AUDIO_OUTPUT) << 20) | (1 << 2)
                }
                (3, VERB_GET_PARAMETER, PARAM_AUDIO_WIDGET_CAP) => {
                    (u32::from(WIDGET_AUDIO_MIXER) << 20) | (1 << 8) | (1 << 1)
                }
                (3, VERB_GET_PARAMETER, PARAM_CONN_LIST_LEN) => 1,
                (3, VERB_GET_CONN_LIST_ENTRY, 0) => 2,
                (4, VERB_GET_PARAMETER, PARAM_AUDIO_WIDGET_CAP) => {
                    (u32::from(WIDGET_PIN_COMPLEX) << 20) | (1 << 8) | (1 << 2)
                }
                (4, VERB_GET_PARAMETER, PARAM_CONN_LIST_LEN) => 1,
                (4, VERB_GET_CONN_LIST_ENTRY, 0) => 3,
                (4, VERB_GET_CONFIG_DEFAULT, 0) => 0x01 << 20,
                _ => 0,
            }
        }
    }

    struct SharedMmio<'a>(&'a RefCell<FakeHdaController>);

    impl MmioBus for SharedMmio<'_> {
        fn read_u32(&self, offset: usize) -> Result<u32, BusFault> {
            let c = self.0.borrow();
            let sd0 = c.sd0();
            match offset {
                REG_GCAP_VER => Ok(c.gcap),
                REG_GCTL => Ok(c.gctl),
                REG_WAKEEN_STATESTS => Ok(c.statests),
                REG_CORBCTL_STS_SIZE | REG_RIRBCTL_STS_SIZE => Ok(0),
                REG_ICS => Ok(c.ics),
                REG_IRR => Ok(c.irr),
                off if off == sd0 + SD_OFF_CTL_STS => Ok(c.sd_ctl),
                off if off == sd0 + SD_OFF_LPIB => Ok(c.sd_lpib),
                off if off == sd0 + SD_OFF_CBL => Ok(c.sd_cbl),
                off if off == sd0 + SD_OFF_LVI => Ok(c.sd_lvi),
                off if off == sd0 + SD_OFF_FIFOS_FMT => Ok(c.sd_fmt),
                off if off == sd0 + SD_OFF_BDLPL => Ok(c.sd_bdlpl),
                off if off == sd0 + SD_OFF_BDLPU => Ok(c.sd_bdlpu),
                _ => Ok(0),
            }
        }

        fn write_u32(&mut self, offset: usize, value: u32) -> Result<(), BusFault> {
            let mut c = self.0.borrow_mut();
            let sd0 = c.sd0();
            match offset {
                REG_GCTL => {
                    c.gctl = value & GCTL_CRST;
                    if (c.gctl & GCTL_CRST) != 0 {
                        c.statests = 0x0001 << 16;
                    }
                }
                REG_WAKEEN_STATESTS => c.statests &= !(value & (0x7FFF << 16)),
                REG_ICW => c.irr = c.handle_verb(value),
                REG_ICS => {
                    if (value & ICS_IRV) != 0 {
                        c.ics &= !ICS_IRV;
                    }
                    if (value & ICS_ICB) != 0 {
                        c.ics = ICS_IRV;
                    }
                }
                off if off == sd0 + SD_OFF_CTL_STS => c.sd_ctl = value,
                off if off == sd0 + SD_OFF_CBL => c.sd_cbl = value,
                off if off == sd0 + SD_OFF_LVI => c.sd_lvi = value,
                off if off == sd0 + SD_OFF_FIFOS_FMT => c.sd_fmt = value,
                off if off == sd0 + SD_OFF_BDLPL => c.sd_bdlpl = value,
                off if off == sd0 + SD_OFF_BDLPU => c.sd_bdlpu = value,
                _ => {}
            }
            Ok(())
        }

        fn read_u64(&self, offset: usize) -> Result<u64, BusFault> {
            let lo = u64::from(self.read_u32(offset)?);
            let hi = u64::from(self.read_u32(offset + 4)?);
            Ok(lo | (hi << 32))
        }

        fn write_u64(&mut self, offset: usize, value: u64) -> Result<(), BusFault> {
            self.write_u32(offset, value as u32)?;
            self.write_u32(offset + 4, (value >> 32) as u32)
        }
    }

    struct SharedDma<'a>(&'a RefCell<FakeHdaDmaPool>);

    impl HdaDmaPool for SharedDma<'_> {
        fn page_phys(&self, page: usize) -> Result<DmaAddress, BusFault> {
            self.0.borrow().page_phys(page)
        }

        fn read_bytes(&self, page: usize, offset: usize, dst: &mut [u8]) -> Result<(), BusFault> {
            self.0.borrow().read_bytes(page, offset, dst)
        }

        fn write_bytes(&mut self, page: usize, offset: usize, src: &[u8]) -> Result<(), BusFault> {
            self.0.borrow_mut().write_bytes(page, offset, src)
        }

        fn zero_page(&mut self, page: usize) -> Result<(), BusFault> {
            self.0.borrow_mut().zero_page(page)
        }
    }

    struct SquareWaveAudio(i16);

    impl AudioSource for SquareWaveAudio {
        fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
            out.fill([self.0, self.0]);
        }
    }

    #[test]
    fn probe_discovers_dac_mixer_speaker_path_and_streams_pcm_over_bdl_ring() {
        let controller = RefCell::new(FakeHdaController::new());
        let dma = RefCell::new(FakeHdaDmaPool::new(0x0010_0000));
        let mut hda =
            IntelHdaDriver::probe_and_init(SharedMmio(&controller), SharedDma(&dma)).expect("init");

        assert_eq!(hda.configured_output().codec_addr(), 0);
        assert_eq!(hda.configured_output().afg_nid(), 1);
        assert_eq!(hda.configured_output().dac_nid(), 2);
        assert_eq!(hda.configured_output().pin_count(), 1);
        {
            let c = controller.borrow();
            assert_eq!(c.dac_fmt_seen, HDA_FMT_48KHZ_16BIT_STEREO);
            assert!(c.pin_eapd_enabled);
            assert_eq!(c.sd_cbl, PCM_RING_BYTES as u32);
            assert_eq!(c.sd_lvi, 3);
            assert_ne!(c.sd_ctl & SD_CTL_RUN, 0);
        }

        let mut tone = SquareWaveAudio(12_000);
        controller.borrow_mut().sd_lpib = 1024;
        hda.set_volume(AudioVolume::clamped(50));
        assert_eq!(hda.pump(&mut tone).expect("pump"), 256);

        let mut first_sample = [0u8; 2];
        dma.borrow()
            .read_bytes(3, 0, &mut first_sample)
            .expect("read dma");
        assert_eq!(i16::from_le_bytes(first_sample), 6_000);

        hda.mute();
        controller.borrow_mut().sd_lpib = 2048;
        assert_eq!(hda.pump(&mut tone).expect("pump muted"), 256);
        let mut muted_sample = [0xFFu8; 2];
        dma.borrow()
            .read_bytes(3, 1024, &mut muted_sample)
            .expect("read muted dma");
        assert_eq!(i16::from_le_bytes(muted_sample), 0);
    }
}
