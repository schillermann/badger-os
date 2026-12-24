//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap x86_64 CMOS RTC real-time clock
//! ([`CmosRtc`], [`RtcTime`]) and ACPI `FACP` / `0xCF9` power-management controller
//! ([`AcpiPowerController`]).

#![forbid(unsafe_code)]

use core::fmt;

use crate::acpi::FadtPowerDescriptor;
use crate::io::{BusFault, PortBus};

/// Standard PC CMOS RTC Index I/O port (`0x70`).
pub const RTC_INDEX_PORT: u16 = 0x0070;
/// Standard PC CMOS RTC Data I/O port (`0x71`).
pub const RTC_DATA_PORT: u16 = 0x0071;
/// Number of consecutive I/O ports spanned by the CMOS RTC (`0x70..=0x71`).
pub const RTC_PORT_SPAN: u16 = 2;

/// CMOS RTC register indices.
pub const RTC_REG_SECONDS: u8 = 0x00;
pub const RTC_REG_MINUTES: u8 = 0x02;
pub const RTC_REG_HOURS: u8 = 0x04;
pub const RTC_REG_STATUS_A: u8 = 0x0A;
pub const RTC_REG_STATUS_B: u8 = 0x0B;

/// CMOS RTC Status Register A bit 7: Update-In-Progress (`UIP`).
const RTC_STATUS_A_UIP: u8 = 1 << 7;
/// CMOS RTC Status Register B bit 1: 24-hour mode (`1` = 24h, `0` = 12h AM/PM).
const RTC_STATUS_B_24H: u8 = 1 << 1;
/// CMOS RTC Status Register B bit 2: Binary mode (`1` = binary, `0` = BCD).
const RTC_STATUS_B_BINARY: u8 = 1 << 2;
/// CMOS RTC Hours bit 7 in 12-hour mode (`1` = PM).
const RTC_HOURS_PM_BIT: u8 = 1 << 7;

/// ACPI `PM1_CNT` Sleep Enable bit (`SLP_EN`, bit 13).
pub const ACPI_PM1_CNT_SLP_EN: u16 = 1 << 13;
/// ACPI `PM1_CNT` `SLP_TYPx` bit shift (bits 12:10).
pub const ACPI_PM1_CNT_SLP_TYP_SHIFT: u16 = 10;

/// Intel ICH / PCI Reset Control I/O port (`0xCF9`).
pub const PCI_RESET_CTRL_PORT: u16 = 0x0CF9;
/// `0xCF9` warm-up write setting `SYS_RST` (`bit 1`) before asserting `RST_CPU` (`bit 2`).
pub const PCI_RESET_PREPARE: u8 = 0x02;
/// `0xCF9` full system reset value (`SYS_RST | RST_CPU = 0x06`, standard on ICH7-M / 1015PX).
pub const PCI_RESET_FULL: u8 = 0x06;

/// Typed failure raised during RTC clock reads or ACPI power transitions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerFault {
    /// Underlying x86_64 I/O port access failed.
    Bus(BusFault),
    /// RTC remained busy (`UIP=1`) or failed double-read stability within its bounded spin budget.
    RtcUnstable,
    /// ACPI FADT `PM1a_CNT` or `_S5_` sleep type was missing so S5 shutdown cannot be issued.
    ShutdownUnsupported,
}

impl fmt::Display for PowerFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bus(b) => write!(f, "x86_64 power/RTC I/O fault: {b}"),
            Self::RtcUnstable => f.write_str("CMOS RTC update did not settle within spin budget"),
            Self::ShutdownUnsupported => {
                f.write_str("ACPI FACP PM1a_CNT or DSDT _S5_ sleep type unavailable")
            }
        }
    }
}

/// Immutable decoded 24-hour wall-clock time read from the PC CMOS RTC (`MC146818`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RtcTime {
    hours: u8,
    minutes: u8,
    seconds: u8,
}

impl RtcTime {
    /// Validated primary constructor (`hours < 24`, `minutes < 60`, `seconds < 60`).
    #[must_use]
    pub const fn new(hours: u8, minutes: u8, seconds: u8) -> Option<Self> {
        if hours >= 24 || minutes >= 60 || seconds >= 60 {
            return None;
        }
        Some(Self {
            hours,
            minutes,
            seconds,
        })
    }

    /// Decodes raw CMOS registers `(hours, minutes, seconds, status_b)` handling BCD/binary and
    /// 12-hour AM/PM vs 24-hour encoding.
    #[must_use]
    pub const fn from_cmos_raw(
        raw_hours: u8,
        raw_minutes: u8,
        raw_seconds: u8,
        status_b: u8,
    ) -> Option<Self> {
        let is_binary = (status_b & RTC_STATUS_B_BINARY) != 0;
        let is_24h = (status_b & RTC_STATUS_B_24H) != 0;
        let is_pm = !is_24h && (raw_hours & RTC_HOURS_PM_BIT) != 0;
        let masked_hours = raw_hours & !RTC_HOURS_PM_BIT;

        let seconds = if is_binary {
            raw_seconds
        } else {
            decode_bcd(raw_seconds)
        };
        let minutes = if is_binary {
            raw_minutes
        } else {
            decode_bcd(raw_minutes)
        };
        let mut hours = if is_binary {
            masked_hours
        } else {
            decode_bcd(masked_hours)
        };

        if !is_24h {
            if is_pm {
                if hours < 12 {
                    hours = hours.saturating_add(12);
                }
            } else if hours == 12 {
                hours = 0;
            }
        }

        Self::new(hours, minutes, seconds)
    }

    /// Hour of day (`0..=23`).
    #[must_use]
    pub const fn hours(self) -> u8 {
        self.hours
    }

    /// Minute (`0..=59`).
    #[must_use]
    pub const fn minutes(self) -> u8 {
        self.minutes
    }

    /// Second (`0..=59`).
    #[must_use]
    pub const fn seconds(self) -> u8 {
        self.seconds
    }

    /// Formats `HH:MM` into a caller-supplied 5-byte ASCII buffer for zero-heap status bars.
    #[must_use]
    pub fn format_hh_mm(self, out: &mut [u8; 5]) -> &str {
        out[0] = b'0' + (self.hours / 10);
        out[1] = b'0' + (self.hours % 10);
        out[2] = b':';
        out[3] = b'0' + (self.minutes / 10);
        out[4] = b'0' + (self.minutes % 10);
        core::str::from_utf8(out).unwrap_or("00:00")
    }
}

#[inline]
const fn decode_bcd(raw: u8) -> u8 {
    ((raw >> 4) * 10).saturating_add(raw & 0x0F)
}

/// Hardware-blind CMOS RTC reader (`ports 0x70`/`0x71`) performing UIP wait + consistent
/// double-read snapshot over any [`PortBus`].
pub struct CmosRtc<P> {
    ports: P,
    spin_budget: usize,
}

impl<P> CmosRtc<P> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(ports: P) -> Self {
        Self {
            ports,
            spin_budget: 1024,
        }
    }

    /// Configures a bounded spin budget for `UIP` polling.
    #[must_use]
    pub const fn with_spin_budget(mut self, spin_budget: usize) -> Self {
        self.spin_budget = if spin_budget == 0 { 1 } else { spin_budget };
        self
    }
}

impl<P: PortBus> CmosRtc<P> {
    fn read_reg(&mut self, reg: u8) -> Result<u8, PowerFault> {
        // Keep NMI enabled (bit 7 = 0) when selecting CMOS register index.
        self.ports
            .write_u8(RTC_INDEX_PORT, reg & 0x7F)
            .map_err(PowerFault::Bus)?;
        self.ports.read_u8(RTC_DATA_PORT).map_err(PowerFault::Bus)
    }

    fn wait_uip_clear(&mut self) -> Result<(), PowerFault> {
        for _ in 0..self.spin_budget {
            let status_a = self.read_reg(RTC_REG_STATUS_A)?;
            if (status_a & RTC_STATUS_A_UIP) == 0 {
                return Ok(());
            }
        }
        Err(PowerFault::RtcUnstable)
    }

    fn read_snapshot(&mut self) -> Result<(u8, u8, u8, u8), PowerFault> {
        self.wait_uip_clear()?;
        let sec = self.read_reg(RTC_REG_SECONDS)?;
        let min = self.read_reg(RTC_REG_MINUTES)?;
        let hrs = self.read_reg(RTC_REG_HOURS)?;
        let stb = self.read_reg(RTC_REG_STATUS_B)?;
        Ok((hrs, min, sec, stb))
    }

    /// Reads a consistent wall-clock [`RtcTime`] using two consecutive matching CMOS snapshots.
    pub fn read_time(&mut self) -> Result<RtcTime, PowerFault> {
        let mut prev = self.read_snapshot()?;
        for _ in 0..8 {
            let next = self.read_snapshot()?;
            if next == prev {
                return RtcTime::from_cmos_raw(next.0, next.1, next.2, next.3)
                    .ok_or(PowerFault::RtcUnstable);
            }
            prev = next;
        }
        Err(PowerFault::RtcUnstable)
    }
}

/// Computes the 16-bit ACPI `PM1_CNT` control word `(slp_typ << 10) | SLP_EN` for S5 power-off.
#[must_use]
pub const fn encode_s5_pm1_cnt(slp_typ: u8) -> u16 {
    (((slp_typ & 0x07) as u16) << ACPI_PM1_CNT_SLP_TYP_SHIFT) | ACPI_PM1_CNT_SLP_EN
}

/// ACPI `FACP` (`PM1a_CNT` + `_S5` + `RESET_REG`) & Intel ICH `0xCF9` power controller over [`PortBus`].
pub struct AcpiPowerController<P> {
    ports: P,
    fadt: Option<FadtPowerDescriptor>,
}

impl<P> AcpiPowerController<P> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(ports: P, fadt: Option<FadtPowerDescriptor>) -> Self {
        Self { ports, fadt }
    }

    /// Borrows the underlying [`PortBus`].
    #[must_use]
    pub const fn ports(&self) -> &P {
        &self.ports
    }
}

impl<P: PortBus> AcpiPowerController<P> {
    /// Issues a clean ACPI Soft-Off (`S5`) by writing `(SLP_TYPa << 10) | SLP_EN` to `PM1a_CNT`
    /// (and `PM1b_CNT` when present in `FACP`).
    pub fn shutdown_s5(&mut self) -> Result<(), PowerFault> {
        let fadt = self.fadt.ok_or(PowerFault::ShutdownUnsupported)?;
        let pm1a = fadt.pm1a_cnt_port();
        let slp_typa = fadt.s5_slp_typa().ok_or(PowerFault::ShutdownUnsupported)?;
        if pm1a == 0 {
            return Err(PowerFault::ShutdownUnsupported);
        }
        self.ports
            .write_u16(pm1a, encode_s5_pm1_cnt(slp_typa))
            .map_err(PowerFault::Bus)?;
        if fadt.pm1b_cnt_port() != 0 {
            if let Some(slp_typb) = fadt.s5_slp_typb() {
                self.ports
                    .write_u16(fadt.pm1b_cnt_port(), encode_s5_pm1_cnt(slp_typb))
                    .map_err(PowerFault::Bus)?;
            }
        }
        Ok(())
    }

    /// Triggers a clean hardware reboot via ACPI `FACP` `RESET_REG` (when supported in I/O space),
    /// falling back to the standard Intel ICH/PCI Reset Control port `0xCF9` (`0x02` -> `0x06`).
    pub fn reboot(&mut self) -> Result<(), PowerFault> {
        if let Some(fadt) = self.fadt {
            if let Some(reset_port) = fadt.reset_reg_io_port() {
                self.ports
                    .write_u8(reset_port, fadt.reset_value())
                    .map_err(PowerFault::Bus)?;
                return Ok(());
            }
        }
        self.ports
            .write_u8(PCI_RESET_CTRL_PORT, PCI_RESET_PREPARE)
            .map_err(PowerFault::Bus)?;
        self.ports
            .write_u8(PCI_RESET_CTRL_PORT, PCI_RESET_FULL)
            .map_err(PowerFault::Bus)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::FakePortBus;

    struct FakeCmosPortBus {
        selected: u8,
        regs: [u8; 16],
    }

    impl FakeCmosPortBus {
        const fn new(hours: u8, minutes: u8, seconds: u8, status_b: u8) -> Self {
            let mut regs = [0u8; 16];
            regs[RTC_REG_SECONDS as usize] = seconds;
            regs[RTC_REG_MINUTES as usize] = minutes;
            regs[RTC_REG_HOURS as usize] = hours;
            regs[RTC_REG_STATUS_A as usize] = 0; // UIP=0
            regs[RTC_REG_STATUS_B as usize] = status_b;
            Self { selected: 0, regs }
        }
    }

    impl PortBus for FakeCmosPortBus {
        fn read_u8(&mut self, port: u16) -> Result<u8, BusFault> {
            if port == RTC_DATA_PORT {
                Ok(self.regs.get(self.selected as usize).copied().unwrap_or(0))
            } else {
                Ok(0)
            }
        }

        fn write_u8(&mut self, port: u16, value: u8) -> Result<(), BusFault> {
            if port == RTC_INDEX_PORT {
                self.selected = value & 0x7F;
            }
            Ok(())
        }

        fn read_u32(&mut self, _port: u16) -> Result<u32, BusFault> {
            Ok(0)
        }

        fn write_u32(&mut self, _port: u16, _value: u32) -> Result<(), BusFault> {
            Ok(())
        }
    }

    #[test]
    fn cmos_rtc_decodes_bcd_24h_and_12h_pm_and_formats_hh_mm() {
        // BCD 24h: 21:47:09 -> 0x21, 0x47, 0x09, status_b = 0x02 (24h, BCD)
        let mut rtc = CmosRtc::new(FakeCmosPortBus::new(0x21, 0x47, 0x09, RTC_STATUS_B_24H));
        let t = rtc.read_time().unwrap();
        assert_eq!(t, RtcTime::new(21, 47, 9).unwrap());
        let mut buf = [0u8; 5];
        assert_eq!(t.format_hh_mm(&mut buf), "21:47");

        // Binary 12h PM: 3:05:12 PM -> 15:05:12
        let pm = RtcTime::from_cmos_raw(3 | RTC_HOURS_PM_BIT, 5, 12, RTC_STATUS_B_BINARY).unwrap();
        assert_eq!(pm, RtcTime::new(15, 5, 12).unwrap());
        assert_eq!(pm.format_hh_mm(&mut buf), "15:05");

        // Binary 12h AM midnight: 12:00:00 AM -> 00:00:00
        let midnight = RtcTime::from_cmos_raw(12, 0, 0, RTC_STATUS_B_BINARY).unwrap();
        assert_eq!(midnight, RtcTime::new(0, 0, 0).unwrap());
    }

    #[test]
    fn acpi_power_controller_writes_s5_pm1a_cnt_and_reboots_via_fadt_or_cf9() {
        let fadt = FadtPowerDescriptor::new(0x0804, 0, Some(5), None, Some(0x0CF9), 0x06);
        let mut power = AcpiPowerController::new(FakePortBus::<8>::new(), Some(fadt));
        power.shutdown_s5().unwrap();
        assert_eq!(
            power.ports.read_u32(0x0804).unwrap(),
            u32::from(encode_s5_pm1_cnt(5))
        );
        assert_eq!(encode_s5_pm1_cnt(5), (5 << 10) | (1 << 13));

        power.reboot().unwrap();
        assert_eq!(power.ports.read_u8(0x0CF9).unwrap(), 0x06);

        // Fallback without FADT uses 0xCF9 sequence (0x02 -> 0x06)
        let mut fallback = AcpiPowerController::new(FakePortBus::<8>::new(), None);
        assert_eq!(fallback.shutdown_s5(), Err(PowerFault::ShutdownUnsupported));
        fallback.reboot().unwrap();
        assert_eq!(fallback.ports().written_bytes(), &[0x02, 0x06]);
    }
}
