//! Codec output jack-sense routing, non-blocking live hotplug ramp, and Realtek ALC288 quirks.

use badger_x86_64::NanoClock;

use crate::codec::{CodecVerbBus, ConfiguredOutput, JackPins};
use crate::driver::HdaDmaPool;
use crate::regs::{
    HdaMmio, HdaVerb, PIN_SENSE_PRESENCE, VERB4_SET_AMP_GAIN_MUTE, VERB_GET_PIN_SENSE,
    VERB_SET_CONNECT_SEL, VERB_SET_EAPD_BTL, VERB_SET_PIN_WIDGET_CTRL, VERB_SET_POWER_STATE,
    VERB_SET_UNSOLICITED_ENABLE,
};
use crate::transport::{delay_ns, VerbTransportState};

/// Realtek ALC288 codec vendor + device ID (`10ec:0288`).
const ALC288_VENDOR_ID: u32 = 0x10EC_0288;
/// Settle delay after `Pin 0x21` `D0` + `PIN_WIDGET_CTRL = 0x00` before `GET_PIN_SENSE`
/// (`35 ms`, matching Linux `ftrace` `32 ms` settle on Realtek ALC288).
const PIN_SENSE_SETTLE_NS: u64 = 35_000_000;
/// Capless headphone amp charge-pump & depop step delay (`80 ms`, matching Linux `ftrace`
/// `0x40 -> 78 ms -> unmute -> 80 ms -> 0xC0` on Realtek ALC288 `Pin 0x21`).
const HP_AMP_STEP_NS: u64 = 80_000_000;
/// Equivalent stereo PCM frames for one `80 ms` non-blocking headphone ramp step (`3840` @ 48 kHz).
const HP_AMP_STEP_FRAMES: u32 = 3_840;
/// Stereo PCM frames pumped between non-blocking `GET_PIN_SENSE` headphone jack checks
/// (`12_000` frames = `250 ms` @ 48 kHz, zero stall on every `pump()` call).
const JACK_POLL_INTERVAL_FRAMES: u32 = 12_000;
/// Maximum `pump()` polls to wait for an in-flight `GET_PIN_SENSE` RIRB reply before resetting.
const JACK_SENSE_MAX_WAIT_POLLS: u8 = 16;

/// Realtek ALC288 widgets Linux `6.8` powers to `D0` on resume (AFG `0x01` + all 16
/// power-controllable widgets in ALC288 silicon), captured on the real Surface Pro 3 with audible
/// 3.5 mm headphones (`docs/hardware/surface-pro3/hda-trace/02-plug-in-headphones.txt` @ `134.083654`).
const ALC288_D0_WIDGETS: [u8; 17] = [
    0x01, 0x02, 0x03, 0x06, 0x08, 0x09, 0x11, 0x12, 0x13, 0x14, 0x17, 0x18, 0x19, 0x1A, 0x1D, 0x1E,
    0x21,
];
/// ALC288 pins Linux parks at `PIN_WIDGET_CTRL = 0x00` before the jack-sense settle
/// (speaker `0x14` and headphone `0x21` included; both are re-enabled afterwards).
const ALC288_PARKED_PINS: [u8; 7] = [0x12, 0x13, 0x14, 0x17, 0x19, 0x1A, 0x21];
/// Unused `[N/A]` ALC288 pin whose EAPD Linux enables alongside the speaker pin.
const ALC288_AUX_EAPD_PIN: u8 = 0x17;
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
/// Linux waits `32 ms` between `Pin 0x21 PIN_WIDGET_CTRL = 0x00` and `GET_PIN_SENSE`.
const LINUX_SENSE_SETTLE_NS: u64 = 32_000_000;

/// Encodes one per-channel `SET_AMP_GAIN_MUTE` write on `nid`.
const fn amp_out(codec: u8, nid: u8, payload: u16) -> HdaVerb {
    HdaVerb::cmd4(codec, nid, VERB4_SET_AMP_GAIN_MUTE, payload)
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

/// Replays Linux's Realtek ALC288 headphone resume sequence (including its `32 ms` sense settle and
/// `80 ms` headphone-amp ramp gaps) and returns the `GET_PIN_SENSE` word.
///
/// Hardware bisection on Surface Pro 3 (2026-12-29) proved the Linux input-pin, input-selector
/// `0x22`, ADC `0x09` and mixer `0x0b`/`0x0c`/`0x0d` amp verbs unnecessary; only the steps below
/// remain. DAC stream/format/gain verbs are omitted (Badger OS binds stream tag `1` at `0 dB`).
fn replay_linux_alc288<M: HdaMmio, D: HdaDmaPool>(
    verbs: &mut VerbTransportState,
    mmio: &mut M,
    dma: &mut D,
    clock: &dyn NanoClock,
    codec: u8,
    pins: JackPins,
) -> u32 {
    let (Some(spk_pin), Some(hp_pin)) = (pins.speaker_pin(), pins.headphone_pin()) else {
        return 0;
    };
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
        // Phase 2: sense the jack, then the 3-step capless headphone ramp
        // `0x40 -> (0x9000, 0xA000) -> 0xC0`.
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
        // Hardware A/B proof on Surface Pro 3 ALC288 (2026-12-29, T1 ❌ / T2 ✅): Pin 0x21
        // ignores combined L+R (`0xB000`) output-amp writes; separate single-channel writes
        // (R `0x9000`, L `0xA000`) are required to unmute the headphone amp.
        let mut session = verbs.session(mmio, dma, clock);
        let _ = session.send_verb(amp_out(codec, hp_pin, AMP_SET_OUT_RIGHT));
        let _ = session.send_verb(amp_out(codec, hp_pin, AMP_SET_OUT_LEFT));
    }
    delay_ns(clock, HP_AMP_STEP_NS);
    let mut session = verbs.session(mmio, dma, clock);
    let _ = session.send_verb(HdaVerb::cmd12(
        codec,
        hp_pin,
        VERB_SET_PIN_WIDGET_CTRL,
        PIN_CTL_OUT_HP,
    ));
    // Phase 3: Linux's minimal headphones-active restore (connection selects discovered from the
    // codec graph, speaker mute, headphone unsolicited enable, EAPD). Headphone amp unmute already
    // ran per-channel in Phase 2 above.
    let hp_sel = HdaVerb::cmd12(
        codec,
        hp_pin,
        VERB_SET_CONNECT_SEL,
        pins.headphone_conn_idx(),
    );
    let spk_sel = HdaVerb::cmd12(
        codec,
        spk_pin,
        VERB_SET_CONNECT_SEL,
        pins.speaker_conn_idx(),
    );
    let spk_ctl = HdaVerb::cmd12(codec, spk_pin, VERB_SET_PIN_WIDGET_CTRL, PIN_CTL_OUT);
    let restore = [
        hp_sel,
        spk_ctl,
        spk_sel,
        HdaVerb::mute_output_amp(codec, spk_pin),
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
pub(crate) struct AudioRouter {
    output: ConfiguredOutput,
    pins: JackPins,
    verbs: VerbTransportState,
    jack: JackPollState,
    telemetry: RouterTelemetry,
}

impl AudioRouter {
    pub(crate) fn init<M: HdaMmio, D: HdaDmaPool>(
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
        let is_alc288 = output.vendor_id() == ALC288_VENDOR_ID;
        if let (Some(spk_pin), Some(hp_pin)) = (pins.speaker_pin(), pins.headphone_pin()) {
            if spk_pin != hp_pin && is_alc288 {
                last_sense =
                    replay_linux_alc288(&mut verbs, mmio, dma, clock, output.codec_addr(), pins);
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
                // Generic capless headphone ramp:
                // 1) Set `hp_pin` `PIN_WIDGET_CTRL = 0x00`, wait `35 ms`, read `GET_PIN_SENSE`.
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
                        PIN_CTL_OUT,
                    ));
                }
                delay_ns(clock, HP_AMP_STEP_NS);
                {
                    let mut session = verbs.session(mmio, dma, clock);
                    // 3) Step 2: unmute `hp_pin` output amp (`0xB000`).
                    let _ = session.send_verb(HdaVerb::unmute_output_amp(codec, hp_pin, 0));
                }
                delay_ns(clock, HP_AMP_STEP_NS);
                {
                    let mut session = verbs.session(mmio, dma, clock);
                    // 4) Step 3: enable `OUT | HP` (`0xC0`) and route speaker.
                    let _ = session.send_verb(HdaVerb::cmd12(
                        codec,
                        hp_pin,
                        VERB_SET_PIN_WIDGET_CTRL,
                        PIN_CTL_OUT_HP,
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

    pub(crate) const fn output(&self) -> ConfiguredOutput {
        self.output
    }

    pub(crate) const fn headphones_active(&self) -> bool {
        self.jack.headphones_active()
    }

    pub(crate) const fn last_sense(&self) -> u32 {
        self.telemetry.last_sense
    }

    pub(crate) const fn afg_boot_power(&self) -> u32 {
        self.telemetry.afg_boot_power
    }

    pub(crate) fn verbs_mut(&mut self) -> &mut VerbTransportState {
        &mut self.verbs
    }

    /// Advances the zero-stall non-blocking `GET_PIN_SENSE` & headphone ramp state machine.
    pub(crate) fn poll_jack<M: HdaMmio, D: HdaDmaPool>(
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
                        // Plugged in live: mute speakers immediately and run the non-blocking
                        // 3-step `0x40 -> 80 ms -> unmute -> 80 ms -> 0xC0` HP charge-pump ramp.
                        let _ = self.verbs.enqueue_nonblocking(
                            mmio,
                            dma,
                            HdaVerb::mute_output_amp(codec, spk_pin),
                        );
                        let _ = self.verbs.enqueue_nonblocking(
                            mmio,
                            dma,
                            HdaVerb::cmd12(codec, hp_pin, VERB_SET_PIN_WIDGET_CTRL, PIN_CTL_OUT),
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
                    if self.output.vendor_id() == ALC288_VENDOR_ID {
                        // ALC288 Pin 0x21 ignores combined `0xB000`; unmute R then L separately.
                        let _ = self.verbs.enqueue_nonblocking(
                            mmio,
                            dma,
                            amp_out(codec, hp_pin, AMP_SET_OUT_RIGHT),
                        );
                        let _ = self.verbs.enqueue_nonblocking(
                            mmio,
                            dma,
                            amp_out(codec, hp_pin, AMP_SET_OUT_LEFT),
                        );
                    } else {
                        let _ = self.verbs.enqueue_nonblocking(
                            mmio,
                            dma,
                            HdaVerb::unmute_output_amp(codec, hp_pin, 0),
                        );
                    }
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
                        HdaVerb::cmd12(codec, hp_pin, VERB_SET_PIN_WIDGET_CTRL, PIN_CTL_OUT_HP),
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
