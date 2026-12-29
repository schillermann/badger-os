//! # `badger-intel-hda`
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap Intel High Definition Audio (`HDA 1.0a`)
//! bus-master PCM audio driver for Badger OS:
//! - Width-accurate (`8`/`16`/`32`-bit) hardware-blind [`HdaMmio`] + [`HdaDmaPool`] separation.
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
mod router;
mod transport;

pub use codec::{CodecVerbBus, ConfiguredOutput, HdaCodec, JackPins, OutputPin};
pub use driver::{
    FakeHdaDmaPool, HdaDmaPool, HdaFault, HdaStreamSnapshot, IntelHdaDriver, PlaybackGain,
    HDA_DMA_PAGES, PCM_FRAME_BYTES, PCM_RING_BYTES,
};
pub use regs::{
    HdaCapabilities, HdaMmio, HdaVerb, MmioWidth, HDA_FMT_48KHZ_16BIT_STEREO, HDA_MMIO_SPAN,
    OUTPUT_STREAM_TAG,
};

#[cfg(test)]
mod tests {
    use core::cell::RefCell;

    use badger_abi::{AudioSource, AudioVolume};
    use badger_dma::DmaAddress;
    use badger_x86_64::{BusFault, FakeNanoClock};

    use super::*;
    use crate::regs::*;

    /// Deterministic simulated Intel HDA controller (Immediate Command mode) validating exact
    /// HDA 1.0a register widths (`U8`/`U16`/`U32`).
    struct FakeHdaController {
        gcap: u16,
        gctl: u32,
        statests: u16,
        ics: u16,
        irr: u32,
        sd_ctl_lo: u8,
        sd_ctl_hi: u8,
        sd_lpib: u32,
        sd_cbl: u32,
        sd_lvi: u16,
        sd_fmt: u16,
        sd_bdlpl: u32,
        sd_bdlpu: u32,
        dac_fmt_seen: u16,
        pin_eapd_enabled: bool,
    }

    impl FakeHdaController {
        const fn new() -> Self {
            let gcap = (4u16 << 12) | (4u16 << 8) | 1;
            Self {
                gcap,
                gctl: 0,
                statests: 0x0001,
                ics: 0,
                irr: 0,
                sd_ctl_lo: 0,
                sd_ctl_hi: 0,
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
            HdaCapabilities::from_gcap(self.gcap).output_stream0_offset()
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
                (0, VERB_GET_PARAMETER, PARAM_VENDOR_ID) => 0x10EC_0269,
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

    impl HdaMmio for SharedMmio<'_> {
        fn read(&self, offset: usize, width: MmioWidth) -> Result<u32, BusFault> {
            let c = self.0.borrow();
            let sd0 = c.sd0();
            match (offset, width) {
                (REG_GCAP, MmioWidth::U16) => Ok(u32::from(c.gcap)),
                (REG_GCTL, MmioWidth::U32) => Ok(c.gctl),
                (REG_STATESTS, MmioWidth::U16) => Ok(u32::from(c.statests)),
                (REG_CORBSIZE | REG_RIRBSIZE, MmioWidth::U8) => Ok(0),
                (REG_ICS, MmioWidth::U16) => Ok(u32::from(c.ics)),
                (REG_IRR, MmioWidth::U32) => Ok(c.irr),
                (off, MmioWidth::U8) if off == sd0 + SD_OFF_CTL_LO => Ok(u32::from(c.sd_ctl_lo)),
                (off, MmioWidth::U8) if off == sd0 + SD_OFF_CTL_HI => Ok(u32::from(c.sd_ctl_hi)),
                (off, MmioWidth::U32) if off == sd0 + SD_OFF_LPIB => Ok(c.sd_lpib),
                (off, MmioWidth::U32) if off == sd0 + SD_OFF_CBL => Ok(c.sd_cbl),
                (off, MmioWidth::U16) if off == sd0 + SD_OFF_LVI => Ok(u32::from(c.sd_lvi)),
                (off, MmioWidth::U16) if off == sd0 + SD_OFF_FMT => Ok(u32::from(c.sd_fmt)),
                (off, MmioWidth::U32) if off == sd0 + SD_OFF_BDLPL => Ok(c.sd_bdlpl),
                (off, MmioWidth::U32) if off == sd0 + SD_OFF_BDLPU => Ok(c.sd_bdlpu),
                _ => Err(BusFault::Unaligned),
            }
        }

        fn write(&mut self, offset: usize, width: MmioWidth, value: u32) -> Result<(), BusFault> {
            let mut c = self.0.borrow_mut();
            let sd0 = c.sd0();
            match (offset, width) {
                (REG_INTCTL | REG_SSYNC | REG_DPLBASE | REG_DPUBASE, MmioWidth::U32)
                | (REG_WAKEEN, MmioWidth::U16) => {}
                (REG_GCTL, MmioWidth::U32) => {
                    c.gctl = value & GCTL_CRST;
                    if (c.gctl & GCTL_CRST) != 0 {
                        c.statests = 0x0001;
                    }
                }
                (REG_STATESTS, MmioWidth::U16) => c.statests &= !(value as u16 & 0x7FFF),
                (REG_ICW, MmioWidth::U32) => c.irr = c.handle_verb(value),
                (REG_ICS, MmioWidth::U16) => {
                    if (value & ICS_IRV) != 0 {
                        c.ics &= !(ICS_IRV as u16);
                    }
                    if (value & ICS_ICB) != 0 {
                        c.ics = ICS_IRV as u16;
                    }
                }
                (off, MmioWidth::U8) if off == sd0 + SD_OFF_CTL_LO => c.sd_ctl_lo = value as u8,
                (off, MmioWidth::U8) if off == sd0 + SD_OFF_CTL_HI => c.sd_ctl_hi = value as u8,
                (off, MmioWidth::U8) if off == sd0 + SD_OFF_STS => {}
                (off, MmioWidth::U32) if off == sd0 + SD_OFF_CBL => c.sd_cbl = value,
                (off, MmioWidth::U16) if off == sd0 + SD_OFF_LVI => c.sd_lvi = value as u16,
                (off, MmioWidth::U16) if off == sd0 + SD_OFF_FMT => c.sd_fmt = value as u16,
                (off, MmioWidth::U32) if off == sd0 + SD_OFF_BDLPL => c.sd_bdlpl = value,
                (off, MmioWidth::U32) if off == sd0 + SD_OFF_BDLPU => c.sd_bdlpu = value,
                _ => return Err(BusFault::Unaligned),
            }
            Ok(())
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
        let clock = FakeNanoClock::stepping(0, 100_000);
        let mut hda =
            IntelHdaDriver::probe_and_init(SharedMmio(&controller), SharedDma(&dma), &clock)
                .expect("init");

        assert_eq!(hda.configured_output().codec_addr(), 0);
        assert_eq!(hda.configured_output().vendor_id(), 0x10EC_0269);
        assert_eq!(hda.configured_output().afg_nid(), 1);
        assert_eq!(hda.configured_output().dac_nid(), 2);
        assert_eq!(hda.configured_output().pin_count(), 1);
        {
            let c = controller.borrow();
            assert_eq!(c.dac_fmt_seen, HDA_FMT_48KHZ_16BIT_STEREO);
            assert!(c.pin_eapd_enabled);
            assert_eq!(c.sd_cbl, PCM_RING_BYTES as u32);
            assert_eq!(c.sd_lvi, 11);
            assert_eq!(c.sd_fmt, HDA_FMT_48KHZ_16BIT_STEREO);
            assert_eq!(c.sd_ctl_hi, OUTPUT_STREAM_TAG << SD_CTL_HI_STRM_SHIFT);
            assert_ne!(u32::from(c.sd_ctl_lo) & SD_CTL_RUN, 0);
        }

        let mut tone = SquareWaveAudio(12_000);
        controller.borrow_mut().sd_lpib = 1024;
        assert_eq!(hda.lpib().expect("lpib"), 1024);
        hda.set_volume(AudioVolume::clamped(50));
        assert_eq!(hda.pump(&mut tone).expect("pump"), 256);

        // `write_pos` starts at `TARGET_LEAD_BYTES` (16 KiB = PCM page offset 4 -> DMA page 5).
        let mut first_sample = [0u8; 2];
        dma.borrow()
            .read_bytes(5, 0, &mut first_sample)
            .expect("read dma");
        assert_eq!(i16::from_le_bytes(first_sample), 6_000);

        hda.mute();
        controller.borrow_mut().sd_lpib = 2048;
        assert_eq!(hda.pump(&mut tone).expect("pump muted"), 256);
        let mut muted_sample = [0xFFu8; 2];
        dma.borrow()
            .read_bytes(5, 1024, &mut muted_sample)
            .expect("read muted dma");
        assert_eq!(i16::from_le_bytes(muted_sample), 0);

        // Simulate a heavy HiDPI frame stall where hardware `SDnLPIB` overruns `write_pos` by 4 KiB:
        // `pump()` must immediately detect the wrap and re-anchor instead of returning 0 frames
        // and letting hardware replay stale cyclic ring audio (doubled/echoing sound).
        hda.unmute();
        controller.borrow_mut().sd_lpib = 22_528;
        let recovered = hda.pump(&mut tone).expect("pump after overrun");
        assert_eq!(recovered, (16_384 - 1024) / PCM_FRAME_BYTES);
    }

    #[derive(Clone, Copy)]
    enum CorbCodecProfile {
        SurfacePro3Alc288,
        HaswellHdmi,
    }

    struct CorbRirbFakeHda {
        profile: CorbCodecProfile,
        gcap: u16,
        gctl: u32,
        statests: u16,
        corb_ctl: u8,
        corb_size: u8,
        corb_wp: u16,
        corb_rp: u16,
        rirb_ctl: u8,
        rirb_size: u8,
        rirb_wp: u16,
        sd_ctl_lo: u8,
        sd_ctl_hi: u8,
        sd_fmt: u16,
        sd_lpib: u32,
        dac02_fmt: u16,
        dac02_stream_ch: u8,
        dac02_amp_gain: Option<u8>,
        dac03_fmt: u16,
        dac03_stream_ch: u8,
        dac03_amp_gain: Option<u8>,
        mixer0c_in0_unmuted: bool,
        mixer0d_in0_unmuted: bool,
        pin14_sel: u8,
        pin14_ctrl: u8,
        pin14_eapd: u8,
        pin14_out_unmuted: bool,
        pin17_ctrl: u8,
        pin17_eapd: u8,
        pin21_sel: u8,
        pin21_ctrl: u8,
        pin21_eapd: u8,
        pin21_out_left_unmuted: bool,
        pin21_out_right_unmuted: bool,
        pin21_plugged: bool,
        coef_index: u16,
        coefs: [u16; 128],
        afg_power: u8,
        afg_d3_entries: u8,
    }

    impl CorbRirbFakeHda {
        const fn new(profile: CorbCodecProfile) -> Self {
            let mut coefs = [0u16; 128];
            // Exact Realtek ALC286/ALC288 (`rt286_index_def`) cold-reset COEF defaults:
            coefs[0x10] = 0x1A22;
            coefs[0x19] = 0x0A17;
            coefs[0x4F] = 0x50E9;
            coefs[0x50] = 0x2000;
            coefs[0x67] = 0x1111;
            coefs[0x68] = 0x1016;
            Self {
                profile,
                gcap: (4u16 << 12) | (4u16 << 8) | 1,
                gctl: 0,
                statests: 0x0001,
                corb_ctl: 0,
                // Advertise 256-entry CORB/RIRB capability (`szcap = 0x04` at bits 7:4).
                corb_size: 0x04 << 4,
                corb_wp: 0,
                corb_rp: 0,
                rirb_ctl: 0,
                rirb_size: 0x04 << 4,
                rirb_wp: 0,
                sd_ctl_lo: 0,
                sd_ctl_hi: 0,
                sd_fmt: 0,
                sd_lpib: 0,
                dac02_fmt: 0,
                dac02_stream_ch: 0,
                dac02_amp_gain: None,
                dac03_fmt: 0,
                dac03_stream_ch: 0,
                dac03_amp_gain: None,
                mixer0c_in0_unmuted: false,
                mixer0d_in0_unmuted: false,
                // Cold-reset state: both pins start at sel=0 so Jack-first ordering must route
                // Pin 0x21 (Headphone) -> 0x0c -> DAC 0x02 and Pin 0x14 (Speaker) -> 0x0d -> DAC 0x03.
                pin14_sel: 0,
                pin14_ctrl: 0,
                pin14_eapd: 0,
                pin14_out_unmuted: false,
                pin17_ctrl: 0,
                pin17_eapd: 0,
                pin21_sel: 0,
                pin21_ctrl: 0,
                pin21_eapd: 0,
                pin21_out_left_unmuted: false,
                pin21_out_right_unmuted: false,
                pin21_plugged: false,
                coef_index: 0,
                coefs,
                // Firmware hands off the AFG in `D0` (set = actual = 0).
                afg_power: 0,
                afg_d3_entries: 0,
            }
        }

        const fn pin21_out_unmuted(&self) -> bool {
            self.pin21_out_left_unmuted && self.pin21_out_right_unmuted
        }

        fn sd0(&self) -> usize {
            HdaCapabilities::from_gcap(self.gcap).output_stream0_offset()
        }

        fn handle_verb(&mut self, verb: u32) -> u32 {
            let nid = ((verb >> 20) & 0xFF) as u8;
            let verb12_id = (verb >> 8) & 0x0FFF;
            let payload8 = (verb & 0xFF) as u8;
            let verb4_id = (verb >> 16) & 0x0F;
            let payload16 = (verb & 0xFFFF) as u16;

            match self.profile {
                CorbCodecProfile::SurfacePro3Alc288 => {
                    self.handle_alc288(nid, verb12_id, payload8, verb4_id, payload16)
                }
                CorbCodecProfile::HaswellHdmi => self.handle_haswell_hdmi(nid, verb12_id, payload8),
            }
        }

        fn handle_alc288(
            &mut self,
            nid: u8,
            verb12_id: u32,
            payload8: u8,
            verb4_id: u32,
            payload16: u16,
        ) -> u32 {
            if nid == REALTEK_COEF_NID && verb4_id == VERB4_SET_COEF_INDEX {
                self.coef_index = payload16;
                return 0;
            }
            if nid == REALTEK_COEF_NID && verb4_id == VERB4_GET_PROC_COEF {
                return u32::from(
                    self.coefs
                        .get(usize::from(self.coef_index))
                        .copied()
                        .unwrap_or(0),
                );
            }
            if nid == REALTEK_COEF_NID && verb4_id == VERB4_SET_PROC_COEF {
                if let Some(slot) = self.coefs.get_mut(usize::from(self.coef_index)) {
                    *slot = payload16;
                }
                return 0;
            }
            if verb4_id == VERB4_SET_CONVERTER_FORMAT {
                match nid {
                    0x02 => self.dac02_fmt = payload16,
                    0x03 => self.dac03_fmt = payload16,
                    _ => {}
                }
                return 0;
            }
            if verb4_id == VERB4_SET_AMP_GAIN_MUTE {
                let is_out = (payload16 & (1 << 15)) != 0;
                let is_in = (payload16 & (1 << 14)) != 0;
                let muted = (payload16 & (1 << 7)) != 0;
                let gain = (payload16 & 0x7F) as u8;
                let idx = ((payload16 >> 8) & 0x0F) as u8;
                match nid {
                    0x02 if is_out && !muted => self.dac02_amp_gain = Some(gain),
                    0x03 if is_out && !muted => self.dac03_amp_gain = Some(gain),
                    0x0c if is_in && idx == 0 && !muted => self.mixer0c_in0_unmuted = true,
                    0x0d if is_in && idx == 0 && !muted => self.mixer0d_in0_unmuted = true,
                    0x14 if is_out => self.pin14_out_unmuted = !muted,
                    0x21 if is_out => {
                        // Surface Pro 3 ALC288 quirk (A/B T1 ❌ / T2 ✅, 2026-12-29):
                        // Pin 0x21 ignores combined L+R (`0xB000`) writes; only separate
                        // single-channel writes (`0x9000` right, `0xA000` left) take effect.
                        let left = (payload16 & (1 << 13)) != 0;
                        let right = (payload16 & (1 << 12)) != 0;
                        if left ^ right {
                            if left {
                                self.pin21_out_left_unmuted = !muted;
                            }
                            if right {
                                self.pin21_out_right_unmuted = !muted;
                            }
                        }
                    }
                    _ => {}
                }
                return 0;
            }
            if nid == 0x01 && verb12_id == VERB_SET_POWER_STATE {
                if payload8 == 0x03 && self.afg_power != 0x03 {
                    self.afg_d3_entries += 1;
                }
                self.afg_power = payload8 & 0x0F;
                return 0;
            }
            if nid == 0x01 && verb12_id == VERB_GET_POWER_STATE {
                let p = u32::from(self.afg_power);
                return (p << 4) | p;
            }
            if verb12_id == VERB_SET_STREAM_CHANNEL {
                match nid {
                    0x02 => self.dac02_stream_ch = payload8,
                    0x03 => self.dac03_stream_ch = payload8,
                    _ => {}
                }
                return 0;
            }
            if verb12_id == VERB_SET_CONNECT_SEL {
                match nid {
                    0x14 => self.pin14_sel = payload8,
                    0x21 => self.pin21_sel = payload8,
                    _ => {}
                }
                return 0;
            }
            if verb12_id == VERB_SET_PIN_WIDGET_CTRL {
                match nid {
                    0x14 => self.pin14_ctrl = payload8,
                    0x17 => self.pin17_ctrl = payload8,
                    0x21 => self.pin21_ctrl = payload8,
                    _ => {}
                }
                return 0;
            }
            if verb12_id == VERB_SET_EAPD_BTL {
                match nid {
                    0x14 => self.pin14_eapd = payload8,
                    0x17 => self.pin17_eapd = payload8,
                    0x21 => self.pin21_eapd = payload8,
                    _ => {}
                }
                return 0;
            }

            match (nid, verb12_id, payload8) {
                (0x00, VERB_GET_PARAMETER, PARAM_VENDOR_ID) => 0x10EC_0288,
                (0x00, VERB_GET_PARAMETER, PARAM_SUBORDINATE_NODE_COUNT) => (0x01 << 16) | 1,
                (0x01, VERB_GET_PARAMETER, PARAM_FUNCTION_GROUP_TYPE) => u32::from(FG_TYPE_AUDIO),
                (0x01, VERB_GET_PARAMETER, PARAM_SUBORDINATE_NODE_COUNT) => (0x02 << 16) | 0x23,
                (0x01, VERB_GET_PARAMETER, PARAM_OUT_AMP_CAP) => 0,
                (0x02 | 0x03, VERB_GET_PARAMETER, PARAM_AUDIO_WIDGET_CAP) => 0x0000_041D,
                (0x02 | 0x03, VERB_GET_PARAMETER, PARAM_OUT_AMP_CAP) => 0x0001_7F7F,
                (0x0c, VERB_GET_PARAMETER, PARAM_AUDIO_WIDGET_CAP) => 0x0020_010B,
                (0x0c, VERB_GET_PARAMETER, PARAM_CONN_LIST_LEN) => 2,
                (0x0c, VERB_GET_CONN_LIST_ENTRY, 0) => 0x0000_0B02,
                (0x0d, VERB_GET_PARAMETER, PARAM_AUDIO_WIDGET_CAP) => 0x0020_010B,
                (0x0d, VERB_GET_PARAMETER, PARAM_CONN_LIST_LEN) => 1,
                (0x0d, VERB_GET_CONN_LIST_ENTRY, 0) => 0x0000_0003,
                (0x13, VERB_GET_PARAMETER, PARAM_AUDIO_WIDGET_CAP) => 0x0040_040B,
                (0x13, VERB_GET_PARAMETER, PARAM_PIN_CAP) => 0x0000_0020,
                (0x13, VERB_GET_CONFIG_DEFAULT, 0) => 0x4000_0000,
                (0x14, VERB_GET_PARAMETER, PARAM_AUDIO_WIDGET_CAP) => 0x0040_050D,
                (0x14, VERB_GET_PARAMETER, PARAM_OUT_AMP_CAP) => 0x8000_0000,
                (0x14, VERB_GET_PARAMETER, PARAM_PIN_CAP) => 0x0001_0010,
                (0x14, VERB_GET_CONFIG_DEFAULT, 0) => 0x9017_0110,
                (0x14, VERB_GET_CONNECT_SEL, 0) => u32::from(self.pin14_sel),
                (0x14, VERB_GET_PARAMETER, PARAM_CONN_LIST_LEN) => 2,
                (0x14, VERB_GET_CONN_LIST_ENTRY, 0) => 0x0000_0D0C,
                (0x17, VERB_GET_PARAMETER, PARAM_AUDIO_WIDGET_CAP) => 0x0040_058D,
                (0x17, VERB_GET_PARAMETER, PARAM_PIN_CAP) => 0x0001_001C,
                (0x17, VERB_GET_CONFIG_DEFAULT, 0) => 0x4111_11F0,
                (0x17, VERB_GET_PARAMETER, PARAM_CONN_LIST_LEN) => 2,
                (0x17, VERB_GET_CONN_LIST_ENTRY, 0) => 0x0000_0D0C,
                (0x21, VERB_GET_PARAMETER, PARAM_AUDIO_WIDGET_CAP) => 0x0040_058D,
                (0x21, VERB_GET_PARAMETER, PARAM_OUT_AMP_CAP) => 0x8000_0000,
                (0x21, VERB_GET_PARAMETER, PARAM_PIN_CAP) => 0x0000_001C,
                (0x21, VERB_GET_CONFIG_DEFAULT, 0) => 0x0321_1020,
                (0x21, VERB_GET_PIN_SENSE, 0) => {
                    if self.pin21_plugged {
                        PIN_SENSE_PRESENCE
                    } else {
                        0
                    }
                }
                (0x21, VERB_GET_CONNECT_SEL, 0) => u32::from(self.pin21_sel),
                (0x21, VERB_GET_PARAMETER, PARAM_CONN_LIST_LEN) => 2,
                (0x21, VERB_GET_CONN_LIST_ENTRY, 0) => 0x0000_0D0C,
                (_, VERB_GET_PARAMETER, PARAM_AUDIO_WIDGET_CAP) => 0x00F0_0000,
                _ => 0,
            }
        }

        fn handle_haswell_hdmi(&self, nid: u8, verb12_id: u32, payload8: u8) -> u32 {
            match (nid, verb12_id, payload8) {
                (0x00, VERB_GET_PARAMETER, PARAM_VENDOR_ID) => 0x8086_2807,
                (0x00, VERB_GET_PARAMETER, PARAM_SUBORDINATE_NODE_COUNT) => (0x01 << 16) | 1,
                (0x01, VERB_GET_PARAMETER, PARAM_FUNCTION_GROUP_TYPE) => u32::from(FG_TYPE_AUDIO),
                (0x01, VERB_GET_PARAMETER, PARAM_SUBORDINATE_NODE_COUNT) => (0x02 << 16) | 6,
                (0x02..=0x04, VERB_GET_PARAMETER, PARAM_AUDIO_WIDGET_CAP) => 0x0000_6611,
                (0x05..=0x07, VERB_GET_PARAMETER, PARAM_AUDIO_WIDGET_CAP) => 0x0040_778D,
                (0x05..=0x07, VERB_GET_PARAMETER, PARAM_PIN_CAP) => 0x0B00_0094,
                (0x05..=0x07, VERB_GET_CONFIG_DEFAULT, 0) => 0x1856_0010,
                _ => 0,
            }
        }
    }

    struct CorbRirbMmio<'a> {
        ctrl: &'a RefCell<CorbRirbFakeHda>,
        dma: &'a RefCell<FakeHdaDmaPool>,
    }

    impl HdaMmio for CorbRirbMmio<'_> {
        fn read(&self, offset: usize, width: MmioWidth) -> Result<u32, BusFault> {
            let c = self.ctrl.borrow();
            let sd0 = c.sd0();
            match (offset, width) {
                (REG_GCAP, MmioWidth::U16) => Ok(u32::from(c.gcap)),
                (REG_GCTL, MmioWidth::U32) => Ok(c.gctl),
                (REG_STATESTS, MmioWidth::U16) => Ok(u32::from(c.statests)),
                (REG_CORBWP, MmioWidth::U16) => Ok(u32::from(c.corb_wp)),
                (REG_CORBRP, MmioWidth::U16) => Ok(u32::from(c.corb_rp)),
                (REG_CORBCTL, MmioWidth::U8) => Ok(u32::from(c.corb_ctl)),
                (REG_CORBSIZE, MmioWidth::U8) => Ok(u32::from(c.corb_size)),
                (REG_RIRBWP, MmioWidth::U16) => Ok(u32::from(c.rirb_wp)),
                (REG_RIRBCTL, MmioWidth::U8) => Ok(u32::from(c.rirb_ctl)),
                (REG_RIRBSIZE, MmioWidth::U8) => Ok(u32::from(c.rirb_size)),
                (off, MmioWidth::U8) if off == sd0 + SD_OFF_CTL_LO => Ok(u32::from(c.sd_ctl_lo)),
                (off, MmioWidth::U8) if off == sd0 + SD_OFF_CTL_HI => Ok(u32::from(c.sd_ctl_hi)),
                (off, MmioWidth::U32) if off == sd0 + SD_OFF_LPIB => Ok(c.sd_lpib),
                (off, MmioWidth::U16) if off == sd0 + SD_OFF_FMT => Ok(u32::from(c.sd_fmt)),
                _ => Err(BusFault::Unaligned),
            }
        }

        fn write(&mut self, offset: usize, width: MmioWidth, value: u32) -> Result<(), BusFault> {
            let mut c = self.ctrl.borrow_mut();
            let sd0 = c.sd0();
            match (offset, width) {
                (
                    REG_INTCTL | REG_SSYNC | REG_DPLBASE | REG_DPUBASE | REG_CORBLBASE
                    | REG_CORBUBASE | REG_RIRBLBASE | REG_RIRBUBASE,
                    MmioWidth::U32,
                )
                | (REG_WAKEEN | REG_RINTCNT, MmioWidth::U16)
                | (REG_CORBSTS | REG_RIRBSTS, MmioWidth::U8) => {}
                (REG_GCTL, MmioWidth::U32) => {
                    c.gctl = value & GCTL_CRST;
                    if (c.gctl & GCTL_CRST) != 0 {
                        c.statests = 0x0001;
                    }
                }
                (REG_STATESTS, MmioWidth::U16) => c.statests &= !(value as u16 & 0x7FFF),
                (REG_CORBCTL, MmioWidth::U8) => c.corb_ctl = value as u8,
                (REG_CORBSIZE, MmioWidth::U8) => {
                    c.corb_size = (c.corb_size & 0xF0) | ((value as u8) & 0x03);
                }
                (REG_CORBRP, MmioWidth::U16) => c.corb_rp = value as u16,
                (REG_CORBWP, MmioWidth::U16) => {
                    c.corb_wp = value as u16;
                    if (u32::from(c.corb_ctl) & CORBCTL_RUN) != 0
                        && (u32::from(c.rirb_ctl) & RIRBCTL_DMA_EN) != 0
                    {
                        let wp = (value & 0xFF) as usize;
                        let mut raw_verb = [0u8; 4];
                        self.dma.borrow().read_bytes(0, wp * 4, &mut raw_verb)?;
                        let resp = c.handle_verb(u32::from_le_bytes(raw_verb));
                        c.rirb_wp = (c.rirb_wp + 1) % 256;
                        let rirb_off = 0x400 + (c.rirb_wp as usize) * 8;
                        let mut rirb_entry = [0u8; 8];
                        rirb_entry[0..4].copy_from_slice(&resp.to_le_bytes());
                        self.dma
                            .borrow_mut()
                            .write_bytes(0, rirb_off, &rirb_entry)?;
                    }
                }
                (REG_RIRBCTL, MmioWidth::U8) => c.rirb_ctl = value as u8,
                (REG_RIRBSIZE, MmioWidth::U8) => {
                    c.rirb_size = (c.rirb_size & 0xF0) | ((value as u8) & 0x03);
                }
                (REG_RIRBWP, MmioWidth::U16) => {
                    if (value & RIRBWP_RST) != 0 {
                        c.rirb_wp = 0;
                    }
                }
                (off, MmioWidth::U8) if off == sd0 + SD_OFF_CTL_LO => c.sd_ctl_lo = value as u8,
                (off, MmioWidth::U8) if off == sd0 + SD_OFF_CTL_HI => c.sd_ctl_hi = value as u8,
                (off, MmioWidth::U8) if off == sd0 + SD_OFF_STS => {}
                (off, MmioWidth::U32)
                    if off == sd0 + SD_OFF_CBL
                        || off == sd0 + SD_OFF_BDLPL
                        || off == sd0 + SD_OFF_BDLPU => {}
                (off, MmioWidth::U16) if off == sd0 + SD_OFF_LVI => {}
                (off, MmioWidth::U16) if off == sd0 + SD_OFF_FMT => c.sd_fmt = value as u16,
                _ => return Err(BusFault::Unaligned),
            }
            Ok(())
        }
    }

    #[test]
    fn surface_pro3_realtek_alc288_configures_speaker_and_headphone_over_corb_rirb() {
        let ctrl = RefCell::new(CorbRirbFakeHda::new(CorbCodecProfile::SurfacePro3Alc288));
        let dma = RefCell::new(FakeHdaDmaPool::new(0x0020_0000));
        let clock = FakeNanoClock::stepping(0, 100_000);
        let hda = IntelHdaDriver::probe_and_init(
            CorbRirbMmio {
                ctrl: &ctrl,
                dma: &dma,
            },
            SharedDma(&dma),
            &clock,
        )
        .expect("ALC288 init");

        let out = hda.configured_output();
        assert_eq!(out.codec_addr(), 0);
        assert_eq!(out.vendor_id(), 0x10EC_0288);
        assert_eq!(out.afg_nid(), 0x01);
        // Jack-first ordering routes Headphone Pin 0x21 -> Mixer 0x0c -> DAC 0x02 first,
        // and Speaker Pin 0x14 -> Mixer 0x0d -> DAC 0x03 second (matching Linux ALC288).
        assert_eq!(out.dac_nid(), 0x02);
        assert_eq!(out.pin_count(), 2);
        assert!(out.has_analog_pins());

        let c = ctrl.borrow();
        // Both DAC 0x02 (Headphone) and DAC 0x03 (Speaker) bind to stream tag 1 at 48 kHz stereo 0 dB!
        assert_eq!(c.dac02_fmt, HDA_FMT_48KHZ_16BIT_STEREO);
        assert_eq!(c.dac02_stream_ch, OUTPUT_STREAM_TAG << 4);
        assert_eq!(c.dac02_amp_gain, Some(0x7F));
        assert!(c.mixer0c_in0_unmuted);
        assert_eq!(c.dac03_fmt, HDA_FMT_48KHZ_16BIT_STEREO);
        assert_eq!(c.dac03_stream_ch, OUTPUT_STREAM_TAG << 4);
        assert_eq!(c.dac03_amp_gain, Some(0x7F));
        assert!(c.mixer0d_in0_unmuted);
        // Speaker Pin 0x14 -> Mixer 0x0d (sel=1), OUT-only (0x40) + EAPD (0x02).
        assert_eq!(c.pin14_sel, 1);
        assert_eq!(c.pin14_ctrl, 0x40);
        assert_eq!(c.pin14_eapd, 0x02);
        assert!(c.pin14_out_unmuted);
        // Headphone Pin 0x21 -> Mixer 0x0c (sel=0, Linux replay), OUT | HP (0xC0), Amp-Out unmuted.
        assert_eq!(c.pin21_sel, 0);
        assert_eq!(c.pin21_ctrl, 0xC0);
        assert_eq!(c.pin21_eapd, 0x00);
        assert!(c.pin21_out_unmuted());
        assert!(!hda.headphones_active());
        assert_eq!(hda.last_pin_sense(), 0);
        // Unused [N/A] Pin 0x17 keeps Pin-ctls=0x00 while enabling EAPD=0x02 (matching Linux trace).
        assert_eq!(c.pin17_ctrl, 0x00);
        assert_eq!(c.pin17_eapd, 0x02);
        // Linux modifies ONLY `COEF 0x10` bit 9 on Realtek ALC288; all other COEFs stay untouched.
        assert_eq!(c.coefs[0x10], 0x1822);
        // `COEF 0x67` is never written (bit 0 is read-only jack status on real hardware).
        assert_eq!(c.coefs[0x67], 0x1111);
        assert_eq!(c.coefs[0x4F], 0x50E9);
        // Boot wakes the AFG straight to `D0` (no `D3` power cycle), reporting the firmware
        // hand-off power state (`D0`) read before the wake-up.
        assert_eq!(c.afg_d3_entries, 0);
        assert_eq!(c.afg_power, 0x00);
        assert_eq!(hda.afg_boot_power(), 0x00);
        assert_eq!(c.sd_fmt, HDA_FMT_48KHZ_16BIT_STEREO);
        assert_eq!(c.sd_ctl_hi, OUTPUT_STREAM_TAG << SD_CTL_HI_STRM_SHIFT);
        assert_ne!(u32::from(c.sd_ctl_lo) & SD_CTL_RUN, 0);
    }

    #[test]
    fn surface_pro3_alc288_boot_with_headphones_and_live_hotplug_switching() {
        let mut fake = CorbRirbFakeHda::new(CorbCodecProfile::SurfacePro3Alc288);
        fake.pin21_plugged = true;
        let ctrl = RefCell::new(fake);
        let dma = RefCell::new(FakeHdaDmaPool::new(0x0024_0000));
        let clock = FakeNanoClock::stepping(0, 100_000);
        let mut hda = IntelHdaDriver::probe_and_init(
            CorbRirbMmio {
                ctrl: &ctrl,
                dma: &dma,
            },
            SharedDma(&dma),
            &clock,
        )
        .expect("ALC288 headphone boot init");

        // Booting with headphones plugged in immediately selects Pin 0x21 and mutes Pin 0x14
        // while keeping both Pin-ctls active (`0xC0` / `0x40`).
        assert!(hda.headphones_active());
        assert_eq!(hda.last_pin_sense(), PIN_SENSE_PRESENCE);
        {
            let c = ctrl.borrow();
            assert!(c.pin21_out_unmuted());
            assert!(!c.pin14_out_unmuted);
            assert_eq!(c.pin21_ctrl, 0xC0);
            assert_eq!(c.pin14_ctrl, 0x40);
        }

        // Live unplug during playback: advance `SDnLPIB` in 2048-frame steps (~250 ms total) and
        // confirm zero-stall non-blocking CORB/RIRB polling switches back to internal speakers.
        let mut source = SquareWaveAudio(500);
        ctrl.borrow_mut().pin21_plugged = false;
        for _ in 0..8 {
            {
                let mut c = ctrl.borrow_mut();
                c.sd_lpib = (c.sd_lpib + 8192) % (PCM_RING_BYTES as u32);
            }
            let _ = hda.pump(&mut source).expect("pump during unplug");
        }
        assert!(!hda.headphones_active());
        assert_eq!(hda.last_pin_sense(), 0);
        {
            let c = ctrl.borrow();
            assert!(c.pin14_out_unmuted);
            assert!(c.pin21_out_unmuted());
            assert_eq!(c.pin21_ctrl, 0xC0);
            assert_eq!(c.pin14_ctrl, 0x40);
        }

        // Live re-plug during playback: clear the fake's Pin 0x21 L/R unmute flags first to prove
        // the non-blocking 3-step `0x40 -> 80 ms -> (0x9000, 0xA000) -> 80 ms -> 0xC0` ramp
        // genuinely unmutes both channels per-channel on ALC288 (not relying on a no-op `0xB000`).
        {
            let mut c = ctrl.borrow_mut();
            c.pin21_out_left_unmuted = false;
            c.pin21_out_right_unmuted = false;
            c.pin21_plugged = true;
        }
        for _ in 0..14 {
            {
                let mut c = ctrl.borrow_mut();
                c.sd_lpib = (c.sd_lpib + 8192) % (PCM_RING_BYTES as u32);
            }
            let _ = hda.pump(&mut source).expect("pump during replug");
        }
        assert!(hda.headphones_active());
        assert_eq!(hda.last_pin_sense(), PIN_SENSE_PRESENCE);
        {
            let c = ctrl.borrow();
            assert!(c.pin21_out_unmuted());
            assert!(!c.pin14_out_unmuted);
            assert_eq!(c.pin21_ctrl, 0xC0);
            assert_eq!(c.pin14_ctrl, 0x40);
        }
    }

    #[test]
    fn haswell_hdmi_codec_reports_zero_analog_pins_and_stops_cleanly() {
        let ctrl = RefCell::new(CorbRirbFakeHda::new(CorbCodecProfile::HaswellHdmi));
        let dma = RefCell::new(FakeHdaDmaPool::new(0x0030_0000));
        let clock = FakeNanoClock::stepping(0, 100_000);
        let mut hda = IntelHdaDriver::probe_and_init(
            CorbRirbMmio {
                ctrl: &ctrl,
                dma: &dma,
            },
            SharedDma(&dma),
            &clock,
        )
        .expect("HDMI fallback init");

        let out = hda.configured_output();
        assert_eq!(out.vendor_id(), 0x8086_2807);
        assert_eq!(out.pin_count(), 0);
        assert!(!out.has_analog_pins());

        hda.stop(&clock);
        let c = ctrl.borrow();
        assert_eq!(u32::from(c.sd_ctl_lo) & SD_CTL_RUN, 0);
        assert_eq!(u32::from(c.corb_ctl) & CORBCTL_RUN, 0);
        assert_eq!(u32::from(c.rirb_ctl) & RIRBCTL_DMA_EN, 0);
    }
}
