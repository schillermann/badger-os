//! CORB/RIRB & Immediate Command codec verb transport, register wait loops, and AFG wake-up.

use badger_x86_64::NanoClock;

use crate::codec::CodecVerbBus;
use crate::driver::{HdaDmaPool, HdaFault};
use crate::regs::{
    HdaMmio, HdaVerb, MmioWidth, CORBCTL_RUN, CORBRP_RST, CORBSTS_CMEI, ICS_ICB, ICS_IRV,
    REG_CORBCTL, REG_CORBLBASE, REG_CORBRP, REG_CORBSIZE, REG_CORBSTS, REG_CORBUBASE, REG_CORBWP,
    REG_ICS, REG_ICW, REG_IRR, REG_RINTCNT, REG_RIRBCTL, REG_RIRBLBASE, REG_RIRBSIZE, REG_RIRBSTS,
    REG_RIRBUBASE, REG_RIRBWP, RIRBCTL_DMA_EN, RIRBSTS_CLEAR_ALL, RIRBWP_RST, VERB_GET_POWER_STATE,
    VERB_SET_POWER_STATE,
};

pub(crate) const CTRL_PAGE: usize = 0;
const CORB_OFFSET: usize = 0x000;
const RIRB_OFFSET: usize = 0x400;

/// Timeout waiting for `GCTL.CRST`, `CORBCTL`, `RIRBCTL`, or `SDnCTL.SRST` transitions (`20 ms`).
pub(crate) const CTRL_TIMEOUT_NS: u64 = 20_000_000;
/// Timeout waiting for `CORBRP_RST` handshake (`2 ms`, tolerating self-clearing Intel chipsets).
const CORBRP_TIMEOUT_NS: u64 = 2_000_000;
/// Timeout waiting for one codec verb response over CORB/RIRB or Immediate Command (`20 ms`).
const VERB_TIMEOUT_NS: u64 = 20_000_000;
/// Safety iteration ceiling guarding against stalled fallback clocks.
pub(crate) const MAX_POLL_ITERS: usize = 200_000;
/// Settle time after the AFG reports actual `D0` before configuring widgets (`20 ms`).
const AFG_D0_SETTLE_NS: u64 = 20_000_000;
/// Upper bound for the AFG to report the requested actual power state (`50 ms`).
const AFG_POWER_TIMEOUT_NS: u64 = 50_000_000;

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
pub(crate) struct VerbTransportState {
    mode: VerbMode,
}

impl VerbTransportState {
    pub(crate) fn open<M: HdaMmio, D: HdaDmaPool>(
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

    pub(crate) fn session<'a, M: HdaMmio, D: HdaDmaPool>(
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
    pub(crate) fn submit_nonblocking<M: HdaMmio, D: HdaDmaPool>(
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
    pub(crate) fn enqueue_nonblocking<M: HdaMmio, D: HdaDmaPool>(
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
    pub(crate) fn try_read_response<M: HdaMmio, D: HdaDmaPool>(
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

    /// Reads the raw firmware-handoff Audio Function Group `GET_POWER_STATE` word, then wakes the
    /// AFG straight to `D0` and lets it settle. A preceding `D3` hold (Linux runtime-resume)
    /// proved unnecessary on Surface Pro 3 hardware (2026-12-29) and cost `~120 ms` of boot time.
    pub(crate) fn wake_afg<M: HdaMmio, D: HdaDmaPool>(
        &mut self,
        mmio: &mut M,
        dma: &mut D,
        clock: &dyn NanoClock,
        codec: u8,
        afg: u8,
    ) -> u32 {
        let boot_power = {
            let mut session = self.session(mmio, dma, clock);
            let state = session
                .send_verb(HdaVerb::cmd12(codec, afg, VERB_GET_POWER_STATE, 0))
                .unwrap_or(0);
            let _ = session.send_verb(HdaVerb::cmd12(codec, afg, VERB_SET_POWER_STATE, 0x00));
            state
        };
        self.wait_afg_power(mmio, dma, clock, codec, afg, 0x00);
        delay_ns(clock, AFG_D0_SETTLE_NS);
        boot_power
    }

    /// Polls `GET_POWER_STATE` until the AFG's actual power state (bits `7:4`) equals `target`.
    fn wait_afg_power<M: HdaMmio, D: HdaDmaPool>(
        &mut self,
        mmio: &mut M,
        dma: &mut D,
        clock: &dyn NanoClock,
        codec: u8,
        afg: u8,
        target: u32,
    ) {
        let start = clock.now_ns();
        while clock.now_ns().saturating_sub(start) < AFG_POWER_TIMEOUT_NS {
            let mut session = self.session(mmio, dma, clock);
            match session.send_verb(HdaVerb::cmd12(codec, afg, VERB_GET_POWER_STATE, 0)) {
                Some(state) if ((state >> 4) & 0x0F) == target => return,
                Some(_) => {}
                None => return,
            }
        }
    }
}

pub(crate) struct HdaVerbSession<'a, M, D> {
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

pub(crate) fn delay_ns(clock: &dyn NanoClock, duration_ns: u64) {
    // Deadline-only wait (no iteration cap): a fixed `MAX_POLL_ITERS` bound silently truncated
    // the `35 ms` jack-sense settle and `80 ms` headphone ramp steps on real HPET hardware.
    let start = clock.now_ns();
    while clock.now_ns().saturating_sub(start) < duration_ns {
        core::hint::spin_loop();
    }
}

pub(crate) fn wait_for_mask<M: HdaMmio>(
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
