//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap Intel i8042 PS/2 controller driver
//! ([`I8042Controller`]) operating strictly over injected `badger_x86_64::PortBus` windows
//! (`0x60` data, `0x64` status/command).

#![forbid(unsafe_code)]

use core::fmt;

use badger_x86_64::{BusFault, PortBus};

/// Standard PC i8042 data I/O port (`0x60`).
pub const PS2_DATA_PORT: u16 = 0x0060;
/// Standard PC i8042 status (read) / command (write) I/O port (`0x64`).
pub const PS2_STATUS_CMD_PORT: u16 = 0x0064;

/// Status register bit 0: Output buffer full (byte available to read from `0x60`).
pub const STATUS_OUTPUT_FULL: u8 = 1 << 0;
/// Status register bit 1: Input buffer full (wait until clear before writing `0x60`/`0x64`).
pub const STATUS_INPUT_FULL: u8 = 1 << 1;
/// Status register bit 5: Output buffer byte came from the auxiliary PS/2 port (mouse/touchpad).
pub const STATUS_AUX_DATA: u8 = 1 << 5;
/// Floating I/O bus sentinel read from `0x64` when no physical i8042 controller is present.
pub const STATUS_BUS_ABSENT: u8 = 0xFF;

/// Read Controller Configuration Byte command.
pub const CMD_READ_CONFIG: u8 = 0x20;
/// Write Controller Configuration Byte command.
pub const CMD_WRITE_CONFIG: u8 = 0x60;
/// Disable auxiliary (mouse/touchpad) PS/2 port.
pub const CMD_DISABLE_AUX: u8 = 0xA7;
/// Enable auxiliary (mouse/touchpad) PS/2 port.
pub const CMD_ENABLE_AUX: u8 = 0xA8;
/// Disable primary (keyboard) PS/2 port.
pub const CMD_DISABLE_KBD: u8 = 0xAD;
/// Enable primary (keyboard) PS/2 port.
pub const CMD_ENABLE_KBD: u8 = 0xAE;
/// Prefix routing the next data byte written to `0x60` to the auxiliary PS/2 device.
pub const CMD_WRITE_AUX: u8 = 0xD4;

/// Controller configuration byte bits: enable IRQ1 (`bit 0`), enable IRQ12 (`bit 1`),
/// enable Set-2 -> Set-1 scancode translation (`bit 6`), clear port clock-disable bits (`4`, `5`).
const CONFIG_IRQ1_ENABLE: u8 = 1 << 0;
const CONFIG_IRQ12_ENABLE: u8 = 1 << 1;
const CONFIG_KBD_CLOCK_DISABLE: u8 = 1 << 4;
const CONFIG_AUX_CLOCK_DISABLE: u8 = 1 << 5;
const CONFIG_TRANSLATION_ENABLE: u8 = 1 << 6;

/// PS/2 device command: restore default parameters (standard 3-byte packet mode for Elantech).
pub const DEV_SET_DEFAULTS: u8 = 0xF6;
/// PS/2 device command: enable data reporting / scanning.
pub const DEV_ENABLE_SCANNING: u8 = 0xF4;
/// Standard PS/2 device acknowledgement byte.
pub const DEV_ACK: u8 = 0xFA;

/// Bounded poll budget waiting for controller input/output readiness (~50 ms ceiling for slow
/// laptop Embedded Controllers like the Eee PC KB3310 on cold SATA boot).
const MAX_WAIT_SPINS: usize = 65_536;
/// Maximum stale bytes drained during controller initialization flush.
const MAX_FLUSH_BYTES: usize = 32;

/// Typed fault emitted by [`I8042Controller`] port I/O or timeout checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ps2Fault {
    /// Underlying confined `PortBus` rejected the access.
    Bus(BusFault),
    /// Floating I/O bus (`0xFF` on `0x64`) indicates no physical i8042 controller is present.
    ControllerAbsent,
    /// Controller input or output buffer did not become ready within its spin budget.
    Timeout,
}

impl fmt::Display for Ps2Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bus(err) => write!(f, "PS/2 port bus fault: {err}"),
            Self::ControllerAbsent => {
                f.write_str("no i8042 PS/2 controller present (floating bus)")
            }
            Self::Timeout => f.write_str("i8042 PS/2 controller poll timed out"),
        }
    }
}

impl From<BusFault> for Ps2Fault {
    fn from(value: BusFault) -> Self {
        Self::Bus(value)
    }
}

/// Tagged byte read from the i8042 output buffer (`0x60`), demuxed via `STATUS_AUX_DATA`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ps2PacketByte {
    /// Scancode byte originating from the primary AT/PS2 keyboard port (IRQ 1).
    Keyboard(u8),
    /// Packet byte originating from the auxiliary mouse / Elantech touchpad port (IRQ 12).
    AuxMouse(u8),
}

/// Pure safe Intel i8042 dual-port PS/2 controller operating through confined data (`0x60`)
/// and status/command (`0x64`) [`PortBus`] windows.
pub struct I8042Controller<D, C> {
    data: D,
    cmd: C,
}

impl<D, C> I8042Controller<D, C> {
    /// Primary code-free constructor binding separate confined `0x60` (`data`) and `0x64` (`cmd`) buses.
    #[must_use]
    pub const fn new(data: D, cmd: C) -> Self {
        Self { data, cmd }
    }

    /// Borrows the data port bus (`0x60`).
    #[must_use]
    pub const fn data_bus(&self) -> &D {
        &self.data
    }

    /// Borrows the status/command port bus (`0x64`).
    #[must_use]
    pub const fn cmd_bus(&self) -> &C {
        &self.cmd
    }
}

impl<D: PortBus, C: PortBus> I8042Controller<D, C> {
    /// Initializes both i8042 ports: flushes stale data, enables IRQ1/IRQ12 + Set-1 translation,
    /// activates keyboard scanning, and puts the auxiliary mouse / Elantech touchpad into
    /// standard 3-byte streaming mode (`0xF6`, `0xF4`).
    pub fn initialize(&mut self) -> Result<(), Ps2Fault> {
        if self.cmd.read_u8(PS2_STATUS_CMD_PORT)? == STATUS_BUS_ABSENT {
            return Err(Ps2Fault::ControllerAbsent);
        }
        let result = self.configure_ports();
        if matches!(result, Err(Ps2Fault::Timeout)) {
            let _ = self.write_command(CMD_ENABLE_KBD);
            let _ = self.write_command(CMD_ENABLE_AUX);
        }
        result
    }

    fn configure_ports(&mut self) -> Result<(), Ps2Fault> {
        self.write_command(CMD_DISABLE_KBD)?;
        self.write_command(CMD_DISABLE_AUX)?;
        self.flush_output_buffer()?;

        self.write_command(CMD_READ_CONFIG)?;
        let raw_cfg = self.read_data_blocking().unwrap_or(0);
        let next_cfg = (raw_cfg & !(CONFIG_KBD_CLOCK_DISABLE | CONFIG_AUX_CLOCK_DISABLE))
            | CONFIG_IRQ1_ENABLE
            | CONFIG_IRQ12_ENABLE
            | CONFIG_TRANSLATION_ENABLE;
        self.write_command(CMD_WRITE_CONFIG)?;
        self.write_data(next_cfg)?;

        self.write_command(CMD_ENABLE_KBD)?;
        self.write_command(CMD_ENABLE_AUX)?;

        // Enable keyboard scanning (best-effort ACK drain so missing ACK does not abort boot).
        let _ = self.write_data(DEV_ENABLE_SCANNING);
        let _ = self.read_data_blocking();

        // Put auxiliary port (Elantech touchpad / PS/2 mouse) into standard 3-byte PS/2 mode.
        let _ = self.write_aux_data(DEV_SET_DEFAULTS);
        let _ = self.read_data_blocking();
        let _ = self.write_aux_data(DEV_ENABLE_SCANNING);
        let _ = self.read_data_blocking();

        self.flush_output_buffer()?;
        Ok(())
    }

    /// Performs a non-blocking poll of the i8042 status register (`0x64`) and reads one tagged
    /// [`Ps2PacketByte`] from `0x60` if `STATUS_OUTPUT_FULL` is set.
    pub fn poll_byte(&mut self) -> Result<Option<Ps2PacketByte>, Ps2Fault> {
        let status = self.cmd.read_u8(PS2_STATUS_CMD_PORT)?;
        if status == STATUS_BUS_ABSENT || (status & STATUS_OUTPUT_FULL) == 0 {
            return Ok(None);
        }
        let byte = self.data.read_u8(PS2_DATA_PORT)?;
        if (status & STATUS_AUX_DATA) != 0 {
            Ok(Some(Ps2PacketByte::AuxMouse(byte)))
        } else {
            Ok(Some(Ps2PacketByte::Keyboard(byte)))
        }
    }

    fn wait_input_empty(&mut self) -> Result<(), Ps2Fault> {
        let mut spins = 0usize;
        while spins < MAX_WAIT_SPINS {
            let status = self.cmd.read_u8(PS2_STATUS_CMD_PORT)?;
            if (status & STATUS_INPUT_FULL) == 0 {
                return Ok(());
            }
            spins += 1;
        }
        Err(Ps2Fault::Timeout)
    }

    fn write_command(&mut self, command: u8) -> Result<(), Ps2Fault> {
        self.wait_input_empty()?;
        self.cmd.write_u8(PS2_STATUS_CMD_PORT, command)?;
        Ok(())
    }

    fn write_data(&mut self, value: u8) -> Result<(), Ps2Fault> {
        self.wait_input_empty()?;
        self.data.write_u8(PS2_DATA_PORT, value)?;
        Ok(())
    }

    fn write_aux_data(&mut self, value: u8) -> Result<(), Ps2Fault> {
        self.write_command(CMD_WRITE_AUX)?;
        self.write_data(value)
    }

    fn read_data_blocking(&mut self) -> Result<u8, Ps2Fault> {
        let mut spins = 0usize;
        while spins < MAX_WAIT_SPINS {
            let status = self.cmd.read_u8(PS2_STATUS_CMD_PORT)?;
            if (status & STATUS_OUTPUT_FULL) != 0 {
                return Ok(self.data.read_u8(PS2_DATA_PORT)?);
            }
            spins += 1;
        }
        Err(Ps2Fault::Timeout)
    }

    fn flush_output_buffer(&mut self) -> Result<(), Ps2Fault> {
        let mut drained = 0usize;
        while drained < MAX_FLUSH_BYTES {
            let status = self.cmd.read_u8(PS2_STATUS_CMD_PORT)?;
            if (status & STATUS_OUTPUT_FULL) == 0 {
                break;
            }
            let _ = self.data.read_u8(PS2_DATA_PORT)?;
            drained += 1;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use badger_x86_64::{BoundedPortBus, FakePortBus};

    use super::*;

    #[test]
    fn i8042_poll_demuxes_keyboard_and_auxiliary_mouse_bytes_by_status_bit() {
        let mut data = FakePortBus::<8>::new();
        let mut cmd = FakePortBus::<8>::new();

        // Empty output buffer -> None.
        cmd.preload(PS2_STATUS_CMD_PORT, 0x00);
        {
            let mut ctrl = I8042Controller::new(
                BoundedPortBus::new(&mut data, PS2_DATA_PORT, 1),
                BoundedPortBus::new(&mut cmd, PS2_STATUS_CMD_PORT, 1),
            );
            assert_eq!(ctrl.poll_byte().unwrap(), None);
        }

        // Keyboard byte ready (STATUS_OUTPUT_FULL, AUX clear).
        cmd.preload(PS2_STATUS_CMD_PORT, u32::from(STATUS_OUTPUT_FULL));
        data.preload(PS2_DATA_PORT, 0x1E); // 'A' make code
        {
            let mut ctrl = I8042Controller::new(
                BoundedPortBus::new(&mut data, PS2_DATA_PORT, 1),
                BoundedPortBus::new(&mut cmd, PS2_STATUS_CMD_PORT, 1),
            );
            assert_eq!(
                ctrl.poll_byte().unwrap(),
                Some(Ps2PacketByte::Keyboard(0x1E))
            );
        }

        // Auxiliary mouse/touchpad byte ready (STATUS_OUTPUT_FULL | STATUS_AUX_DATA).
        cmd.preload(
            PS2_STATUS_CMD_PORT,
            u32::from(STATUS_OUTPUT_FULL | STATUS_AUX_DATA),
        );
        data.preload(PS2_DATA_PORT, 0x09);
        {
            let mut ctrl = I8042Controller::new(
                BoundedPortBus::new(&mut data, PS2_DATA_PORT, 1),
                BoundedPortBus::new(&mut cmd, PS2_STATUS_CMD_PORT, 1),
            );
            assert_eq!(
                ctrl.poll_byte().unwrap(),
                Some(Ps2PacketByte::AuxMouse(0x09))
            );
        }
    }

    struct SplitStatusPortBus {
        status: u8,
        writes: [u8; 32],
        write_len: usize,
    }

    impl SplitStatusPortBus {
        const fn new(status: u8) -> Self {
            Self {
                status,
                writes: [0; 32],
                write_len: 0,
            }
        }

        fn written(&self) -> &[u8] {
            &self.writes[..self.write_len]
        }
    }

    impl PortBus for SplitStatusPortBus {
        fn read_u8(&mut self, _port: u16) -> Result<u8, BusFault> {
            Ok(self.status)
        }

        fn write_u8(&mut self, _port: u16, value: u8) -> Result<(), BusFault> {
            if self.write_len < self.writes.len() {
                self.writes[self.write_len] = value;
                self.write_len += 1;
            }
            Ok(())
        }

        fn read_u32(&mut self, port: u16) -> Result<u32, BusFault> {
            self.read_u8(port).map(u32::from)
        }

        fn write_u32(&mut self, port: u16, value: u32) -> Result<(), BusFault> {
            self.write_u8(port, value as u8)
        }
    }

    #[test]
    fn i8042_initialize_enables_both_ports_and_streams_aux_mouse() {
        let mut data = FakePortBus::<8>::new();
        let mut cmd = SplitStatusPortBus::new(0x00);
        data.preload(PS2_DATA_PORT, 0x00);

        {
            let mut ctrl = I8042Controller::new(
                BoundedPortBus::new(&mut data, PS2_DATA_PORT, 1),
                BoundedPortBus::new(&mut cmd, PS2_STATUS_CMD_PORT, 1),
            );
            ctrl.initialize().unwrap();
        }

        let cmds = cmd.written();
        assert!(cmds.contains(&CMD_DISABLE_KBD));
        assert!(cmds.contains(&CMD_DISABLE_AUX));
        assert!(cmds.contains(&CMD_WRITE_CONFIG));
        assert!(cmds.contains(&CMD_ENABLE_KBD));
        assert!(cmds.contains(&CMD_ENABLE_AUX));
        assert!(cmds.contains(&CMD_WRITE_AUX));

        let data_writes = data.written_bytes();
        assert!(data_writes.contains(&DEV_SET_DEFAULTS));
        assert!(data_writes.contains(&DEV_ENABLE_SCANNING));
    }

    #[test]
    fn i8042_rejects_out_of_range_port_bus_configuration() {
        let data = BoundedPortBus::new(FakePortBus::<4>::new(), 0x3F8, 8);
        let cmd = BoundedPortBus::new(FakePortBus::<4>::new(), PS2_STATUS_CMD_PORT, 1);
        let mut ctrl = I8042Controller::new(data, cmd);
        assert_eq!(ctrl.initialize(), Err(Ps2Fault::Bus(BusFault::OutOfRange)));
    }

    #[test]
    fn i8042_detects_absent_controller_on_floating_0xff_bus() {
        let mut data = FakePortBus::<4>::new();
        let mut cmd = FakePortBus::<4>::new();
        cmd.preload(PS2_STATUS_CMD_PORT, u32::from(STATUS_BUS_ABSENT));
        let mut ctrl = I8042Controller::new(
            BoundedPortBus::new(&mut data, PS2_DATA_PORT, 1),
            BoundedPortBus::new(&mut cmd, PS2_STATUS_CMD_PORT, 1),
        );
        assert_eq!(ctrl.initialize(), Err(Ps2Fault::ControllerAbsent));
        assert_eq!(ctrl.poll_byte().unwrap(), None);
    }
}
