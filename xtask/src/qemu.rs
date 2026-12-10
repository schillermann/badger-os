use std::ffi::OsString;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use crate::cargo::{ArtifactProfile, DesktopDeviceProfile, DeviceProfile, HeadlessDeviceProfile};
use crate::task::{AnnouncedTask, DynamicProcess, Sequence, Task};

const VIRTIO_BLK_IMAGE_BYTES: usize = 64 * 1024;
const VIRTIO_NET_MAC: &str = "52:54:00:12:34:56";

/// Scratch 64 KiB raw block image backing QEMU `virt`'s `virtio-blk-device`.
struct ScratchVirtioDisk {
    path: PathBuf,
}

impl ScratchVirtioDisk {
    fn prepare(workspace: &Path) -> Result<Self, String> {
        let target_dir = workspace.join("target");
        fs::create_dir_all(&target_dir)
            .map_err(|err| format!("failed to prepare target directory: {err}"))?;
        let path = target_dir.join("qemu-virt-blk.img");
        fs::write(&path, [0_u8; VIRTIO_BLK_IMAGE_BYTES])
            .map_err(|err| format!("failed to initialize scratch VirtIO disk image: {err}"))?;
        Ok(Self { path })
    }

    fn drive_arg(&self) -> OsString {
        let mut arg = OsString::from("if=none,id=blk0,format=raw,file=");
        arg.push(self.path.as_os_str());
        arg
    }
}

/// Shared VirtIO 1.2 MMIO v2 device flags (`blk`, `net`, plus any profile-supplied devices)
/// for QEMU `virt`.
struct VirtioDeviceArgs<'a, D> {
    disk: &'a ScratchVirtioDisk,
    device: &'a D,
}

impl<'a, D: DeviceProfile> VirtioDeviceArgs<'a, D> {
    const fn new(disk: &'a ScratchVirtioDisk, device: &'a D) -> Self {
        Self { disk, device }
    }

    fn as_args(&self) -> Vec<OsString> {
        let mut args = vec![
            OsString::from("-global"),
            OsString::from("virtio-mmio.force-legacy=false"),
            OsString::from("-drive"),
            self.disk.drive_arg(),
            OsString::from("-device"),
            OsString::from("virtio-blk-device,drive=blk0"),
            OsString::from("-netdev"),
            OsString::from("user,id=net0"),
            OsString::from("-device"),
            OsString::from(format!(
                "virtio-net-device,netdev=net0,mac={VIRTIO_NET_MAC}"
            )),
        ];
        args.extend(
            self.device
                .qemu_extra_virtio_args()
                .iter()
                .map(OsString::from),
        );
        args
    }
}

/// Output display mode for interactive [`QemuMachine`] launches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QemuDisplayMode {
    /// Headless serial-only console (`-nographic`).
    Headless,
    /// Graphical window backed by `virtio-gpu-device` + `virtio-keyboard-device` with serial stdio.
    Graphical,
}

/// Launches the compiled `adapter-aarch64` image interactively inside `qemu-system-aarch64`.
pub struct QemuMachine<'a, P, D = HeadlessDeviceProfile> {
    workspace: &'a Path,
    profile: P,
    device: D,
    display: QemuDisplayMode,
}

impl<'a, P, D> QemuMachine<'a, P, D> {
    /// Primary code-free constructor specifying `device` profile and `display` mode.
    pub const fn with_device(
        workspace: &'a Path,
        profile: P,
        device: D,
        display: QemuDisplayMode,
    ) -> Self {
        Self {
            workspace,
            profile,
            device,
            display,
        }
    }
}

impl<'a, P> QemuMachine<'a, P, HeadlessDeviceProfile> {
    /// Secondary constructor launching headless (`-nographic`) interactive UART shell mode.
    pub const fn new(workspace: &'a Path, profile: P) -> Self {
        Self::with_device(
            workspace,
            profile,
            HeadlessDeviceProfile::new(),
            QemuDisplayMode::Headless,
        )
    }
}

impl<'a, P> QemuMachine<'a, P, DesktopDeviceProfile> {
    /// Secondary constructor launching graphical QEMU VirtIO-GPU + VirtIO-Input desktop mode.
    pub const fn graphical(workspace: &'a Path, profile: P) -> Self {
        Self::with_device(
            workspace,
            profile,
            DesktopDeviceProfile::new(),
            QemuDisplayMode::Graphical,
        )
    }
}

/// Launches the compiled `adapter-riscv64` ELF interactively inside `qemu-system-riscv64` (`virt`).
pub struct QemuRiscvMachine<'a, P> {
    workspace: &'a Path,
    profile: P,
}

impl<'a, P> QemuRiscvMachine<'a, P> {
    pub const fn new(workspace: &'a Path, profile: P) -> Self {
        Self { workspace, profile }
    }
}

impl<P: ArtifactProfile> Task for QemuRiscvMachine<'_, P> {
    fn perform(&self) -> Result<(), String> {
        let elf = self.profile.binary_path(
            self.workspace,
            "riscv64gc-unknown-none-elf",
            "adapter-riscv64",
        );
        let args = vec![
            OsString::from("-M"),
            OsString::from("virt"),
            OsString::from("-smp"),
            OsString::from("2"),
            OsString::from("-m"),
            OsString::from("512M"),
            OsString::from("-nographic"),
            OsString::from("-bios"),
            OsString::from("default"),
            OsString::from("-kernel"),
            elf.into_os_string(),
        ];
        DynamicProcess::new(self.workspace, "qemu-system-riscv64", args).perform()
    }
}

impl<P: ArtifactProfile, D: DeviceProfile> Task for QemuMachine<'_, P, D> {
    fn perform(&self) -> Result<(), String> {
        let image = self.profile.binary_path(
            self.workspace,
            "aarch64-unknown-none",
            self.device.image_name(),
        );
        let disk = ScratchVirtioDisk::prepare(self.workspace)?;
        let mut args = vec![
            OsString::from("-M"),
            OsString::from("virt"),
            OsString::from("-cpu"),
            OsString::from("cortex-a72"),
            OsString::from("-smp"),
            OsString::from("4"),
            OsString::from("-m"),
            OsString::from("512M"),
        ];
        args.extend(VirtioDeviceArgs::new(&disk, &self.device).as_args());
        match self.display {
            QemuDisplayMode::Headless => {
                args.push(OsString::from("-nographic"));
            }
            QemuDisplayMode::Graphical => {
                args.push(OsString::from("-serial"));
                args.push(OsString::from("stdio"));
            }
        }
        args.push(OsString::from("-kernel"));
        args.push(image.into_os_string());
        DynamicProcess::new(self.workspace, "qemu-system-aarch64", args).perform()
    }
}

/// Evaluation verdict of a captured bare-metal serial boot stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BootVerdict {
    Incomplete,
    Ready,
    Panicked,
}

/// Captured serial boot transcript classifying bring-up completion vs kernel panic
/// polymorphically against a [`DeviceProfile`].
struct BootTranscript<'a, D> {
    device: &'a D,
    bytes: Vec<u8>,
}

impl<'a, D: DeviceProfile> BootTranscript<'a, D> {
    const fn new(device: &'a D) -> Self {
        Self {
            device,
            bytes: Vec::new(),
        }
    }

    fn append(&mut self, chunk: &[u8]) {
        self.bytes.extend_from_slice(chunk);
    }

    fn verdict(&self) -> BootVerdict {
        let text = String::from_utf8_lossy(&self.bytes);
        if text.contains("[PANIC]") {
            return BootVerdict::Panicked;
        }
        let core_ready = text.contains(
            "[VIRTIO] Self-test ok: VirtIO-Blk (128 sectors R/W) & VirtIO-Net (52:54:00:12:34:56) + 3-tier NetCap verified\r\n",
        ) && text.contains(
            "[INIT ] Root Capability Authority verified (3 services from declarative manifest, sealed)\r\n",
        ) && text.contains("[FDT  ] Board 'linux,dummy-virt'")
            && text.contains(
                "[FDT  ] Peripherals: UART=0x09000000..0x09001000 (IRQ 33), GICD=0x08000000..0x08010000, GICC=0x08010000..0x08020000, Timer=PPI 30\r\n",
            )
            && text.contains("[TRAP ] VBAR_EL1 installed at ")
            && text.contains("[MMU  ] 4-level VMSAv8-64 active ")
            && text.contains(
                "[MMU  ] Self-test ok: TTBR1 W^X + guard page & TTBR0 ASID isolation verified\r\n",
            )
            && text.contains("[GIC  ] GICv2 active ")
            && text
                .contains("[TRAP ] Self-test ok: SVC sync trap & GICv2 SGI 0 -> EOI verified\r\n")
            && text.contains("[TIME ] ARM Generic Timer active ")
            && text.contains(
                "[TIME ] Self-test ok: CNTP PPI 30 -> VBAR_EL1 -> TimerTick & MonotonicClock verified\r\n",
            )
            && text.contains("[SCHED] EL0 context bank active ")
            && text.contains(
                "[SCHED] Self-test ok: EL0 preemption, ASID context switch, CPU/RAM quotas & TimerCap trap verified\r\n",
            )
            && text.contains(
                "[IPC  ] Self-test ok: 6-word EL0 Call/Reply + zero-copy Move unmap & Freeze share verified\r\n",
            )
            && text.contains(
                "[APP  ] Self-test ok: 2 isolated EL0 Rust processes exchanged 6-word RPC & zero-copy Move 4 KiB EnvelopePage\r\n",
            )
            && text.contains(
                "[DRV  ] PL011 EL0 driver active: MmioCap + SPI 33 IrqCap verified\r\n",
            )
            && text.contains(
                "[DRV  ] Self-test ok: EL0 PL011 driver MmioCap mapping, SPI 33 IrqCap delivery & cleanup verified\r\n",
            )
            && text.contains("[CPU ] Architecture aarch64 active in EL1\r\n")
            && text.contains("[CAPS] ASID: 16-bit hardware")
            && text.contains("[OK  ] Kernel up and running (idle loop).\r\n");

        if core_ready && self.device.matches_boot_transcript(&text) {
            BootVerdict::Ready
        } else {
            BootVerdict::Incomplete
        }
    }

    fn render(&self) -> String {
        String::from_utf8_lossy(&self.bytes).into_owned()
    }
}

/// Background stream relay forwarding QEMU serial chunks into an `mpsc` channel.
struct SerialPump<R> {
    stdout: R,
    tx: mpsc::Sender<Result<Vec<u8>, String>>,
}

impl<R: Read> SerialPump<R> {
    const fn new(stdout: R, tx: mpsc::Sender<Result<Vec<u8>, String>>) -> Self {
        Self { stdout, tx }
    }

    fn run(mut self) {
        let mut chunk = [0_u8; 256];
        loop {
            match self.stdout.read(&mut chunk) {
                Ok(0) => break,
                Ok(count) if self.tx.send(Ok(chunk[..count].to_vec())).is_err() => break,
                Ok(_) => {}
                Err(err) => {
                    let _ = self.tx.send(Err(err.to_string()));
                    break;
                }
            }
        }
    }
}

/// Headless QEMU process guard that automatically kills and reaps the emulator on `Drop`.
struct PipedQemu {
    child: Child,
    serial_rx: Receiver<Result<Vec<u8>, String>>,
}

impl PipedQemu {
    fn spawn<D: DeviceProfile>(
        workspace: &Path,
        board: &str,
        image: &Path,
        device: &D,
    ) -> Result<Self, String> {
        let disk = ScratchVirtioDisk::prepare(workspace)?;
        let mut child = Command::new("qemu-system-aarch64")
            .current_dir(workspace)
            .args(["-M", board, "-cpu", "cortex-a72", "-smp", "4", "-m", "128M"])
            .args(VirtioDeviceArgs::new(&disk, device).as_args())
            .args(["-display", "none", "-serial", "stdio", "-kernel"])
            .arg(image)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|err| format!("unable to spawn qemu-system-aarch64 ({board}): {err}"))?;

        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| String::from("missing piped stdout from QEMU"))?;

        let (tx, serial_rx) = mpsc::channel();
        thread::spawn(move || SerialPump::new(stdout, tx).run());

        Ok(Self { child, serial_rx })
    }

    fn await_ready<D: DeviceProfile>(
        &self,
        board: &str,
        device: &D,
        timeout: Duration,
    ) -> Result<(), String> {
        let deadline = Instant::now() + timeout;
        let mut transcript = BootTranscript::new(device);

        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(format!(
                    "QEMU boot probe on `{board}` timed out; output:\n{}",
                    transcript.render()
                ));
            }
            let chunk = self
                .serial_rx
                .recv_timeout(remaining)
                .map_err(|_| {
                    format!(
                        "QEMU boot probe on `{board}` ended prematurely; output:\n{}",
                        transcript.render()
                    )
                })?
                .map_err(|err| format!("QEMU serial pipe read error: {err}"))?;

            transcript.append(&chunk);
            match transcript.verdict() {
                BootVerdict::Ready => return Ok(()),
                BootVerdict::Panicked => {
                    return Err(format!(
                        "kernel panicked on `{board}`:\n{}",
                        transcript.render()
                    ));
                }
                BootVerdict::Incomplete => {}
            }
        }
    }
}

impl Drop for PipedQemu {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Automated headless QEMU boot probe verifying `adapter-aarch64` bring-up on `board`
/// under a specific ADR-005 [`DeviceProfile`].
pub struct QemuBootProbe<'a, P, D = DesktopDeviceProfile> {
    workspace: &'a Path,
    board: &'a str,
    profile: P,
    device: D,
}

impl<'a, P, D> QemuBootProbe<'a, P, D> {
    /// Primary code-free constructor.
    pub const fn with_device(workspace: &'a Path, board: &'a str, profile: P, device: D) -> Self {
        Self {
            workspace,
            board,
            profile,
            device,
        }
    }
}

impl<'a, P> QemuBootProbe<'a, P, DesktopDeviceProfile> {
    /// Secondary constructor probing the Classic PC graphical desktop profile.
    pub const fn new(workspace: &'a Path, board: &'a str, profile: P) -> Self {
        Self::with_device(workspace, board, profile, DesktopDeviceProfile::new())
    }
}

impl<'a, P> QemuBootProbe<'a, P, HeadlessDeviceProfile> {
    /// Secondary constructor probing the Headless SBC / Bring-up profile.
    pub const fn headless(workspace: &'a Path, board: &'a str, profile: P) -> Self {
        Self::with_device(workspace, board, profile, HeadlessDeviceProfile::new())
    }
}

impl<P: ArtifactProfile, D: DeviceProfile> Task for QemuBootProbe<'_, P, D> {
    fn perform(&self) -> Result<(), String> {
        let image = self.profile.binary_path(
            self.workspace,
            "aarch64-unknown-none",
            self.device.image_name(),
        );
        let qemu = PipedQemu::spawn(self.workspace, self.board, &image, &self.device)?;
        qemu.await_ready(self.board, &self.device, Duration::from_secs(5))
    }
}

type DesktopProbe<'a, P> = AnnouncedTask<'static, QemuBootProbe<'a, P, DesktopDeviceProfile>>;
type HeadlessProbe<'a, P> = AnnouncedTask<'static, QemuBootProbe<'a, P, HeadlessDeviceProfile>>;
type SmokePipeline<'a, P> =
    Sequence<DesktopProbe<'a, P>, Sequence<DesktopProbe<'a, P>, HeadlessProbe<'a, P>>>;

/// Envelope executing QEMU boot smoke tests across both `EL1` (`virt`) and `EL2 -> EL1`
/// (`virt,virtualization=on`) for the desktop profile plus `EL1` for the headless profile.
pub struct QemuSmokeTest<'a, P> {
    inner: SmokePipeline<'a, P>,
}

impl<'a, P: Copy> QemuSmokeTest<'a, P> {
    const fn from_inner(inner: SmokePipeline<'a, P>) -> Self {
        Self { inner }
    }

    /// Secondary constructor probing desktop (`EL1` + `EL2 -> EL1`) and headless (`EL1`) profiles.
    pub const fn new(workspace: &'a Path, profile: P) -> Self {
        Self::from_inner(Sequence::new(
            AnnouncedTask::new(
                "Probing QEMU desktop boot in direct EL1 mode (-M virt)",
                QemuBootProbe::new(workspace, "virt", profile),
            ),
            Sequence::new(
                AnnouncedTask::new(
                    "Probing QEMU desktop boot via EL2 -> EL1 transition (-M virt,virtualization=on)",
                    QemuBootProbe::new(workspace, "virt,virtualization=on", profile),
                ),
                AnnouncedTask::new(
                    "Probing QEMU headless profile boot in direct EL1 mode (-M virt, no GPU)",
                    QemuBootProbe::headless(workspace, "virt", profile),
                ),
            ),
        ))
    }
}

impl<P: ArtifactProfile> Task for QemuSmokeTest<'_, P> {
    fn perform(&self) -> Result<(), String> {
        self.inner.perform()
    }
}

/// Polymorphic OVMF UEFI firmware path locator for `qemu-system-x86_64` (`q35`).
pub struct OvmfFirmwareLocator<'a> {
    candidates: &'a [&'a str],
}

impl<'a> OvmfFirmwareLocator<'a> {
    /// Standard Linux distribution paths for OVMF UEFI code images.
    pub const STANDARD_PATHS: &'static [&'static str] = &[
        "/usr/share/OVMF/OVMF_CODE.fd",
        "/usr/share/OVMF/OVMF_CODE_4M.fd",
        "/usr/share/edk2/ovmf/OVMF_CODE.fd",
        "/usr/share/qemu/OVMF.fd",
    ];

    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(candidates: &'a [&'a str]) -> Self {
        Self { candidates }
    }

    /// Secondary constructor using standard Linux OVMF locations.
    #[must_use]
    pub const fn standard() -> Self {
        Self::new(Self::STANDARD_PATHS)
    }

    /// Resolves the first existing OVMF firmware image, checking `OVMF_CODE` env first.
    pub fn locate(&self) -> Result<PathBuf, String> {
        if let Ok(env_path) = std::env::var("OVMF_CODE") {
            let path = PathBuf::from(&env_path);
            if path.exists() {
                return Ok(path);
            }
            return Err(format!(
                "OVMF_CODE environment variable points to missing file `{env_path}`"
            ));
        }
        for candidate in self.candidates {
            let path = Path::new(candidate);
            if path.exists() {
                return Ok(path.to_path_buf());
            }
        }
        Err(String::from(
            "OVMF UEFI firmware not found (install `ovmf` or set `OVMF_CODE=/path/to/OVMF_CODE.fd`)",
        ))
    }
}

/// Immutable `qemu-system-x86_64` (`q35` + OVMF + Intel VT-d IOMMU + PCID) command-line builder.
pub struct QemuX86Args<'a> {
    ovmf_code: &'a Path,
    esp_image: &'a Path,
    display: QemuDisplayMode,
}

impl<'a> QemuX86Args<'a> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(ovmf_code: &'a Path, esp_image: &'a Path, display: QemuDisplayMode) -> Self {
        Self {
            ovmf_code,
            esp_image,
            display,
        }
    }

    /// Renders the complete `qemu-system-x86_64` argument vector.
    #[must_use]
    pub fn as_args(&self) -> Vec<OsString> {
        let mut pflash = OsString::from("if=pflash,format=raw,readonly=on,file=");
        pflash.push(self.ovmf_code.as_os_str());
        let mut esp_drive = OsString::from("if=ide,format=raw,file=");
        esp_drive.push(self.esp_image.as_os_str());

        let mut args = vec![
            OsString::from("-machine"),
            OsString::from("q35,kernel-irqchip=split"),
            OsString::from("-device"),
            OsString::from("intel-iommu,intremap=on"),
            OsString::from("-cpu"),
            OsString::from("qemu64,+pcid"),
            OsString::from("-smp"),
            OsString::from("2"),
            OsString::from("-m"),
            OsString::from("512M"),
            OsString::from("-drive"),
            pflash,
            OsString::from("-drive"),
            esp_drive,
        ];
        match self.display {
            QemuDisplayMode::Graphical => {
                args.push(OsString::from("-vga"));
                args.push(OsString::from("std"));
                args.push(OsString::from("-serial"));
                args.push(OsString::from("stdio"));
            }
            QemuDisplayMode::Headless => {
                args.push(OsString::from("-nographic"));
            }
        }
        args
    }
}

/// Launches the verified UEFI FAT32 ESP image (`badger-uefi-esp.img`) inside
/// `qemu-system-x86_64` (`q35` + OVMF + Intel VT-d IOMMU).
pub struct QemuX86Machine<'a, P> {
    workspace: &'a Path,
    profile: P,
    display: QemuDisplayMode,
}

impl<'a, P> QemuX86Machine<'a, P> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn with_display(workspace: &'a Path, profile: P, display: QemuDisplayMode) -> Self {
        Self {
            workspace,
            profile,
            display,
        }
    }

    /// Secondary constructor launching graphical UEFI GOP desktop mode (`-vga std`).
    #[must_use]
    pub const fn new(workspace: &'a Path, profile: P) -> Self {
        Self::with_display(workspace, profile, QemuDisplayMode::Graphical)
    }

    /// Secondary constructor launching ADR-005 headless serial-only mode (`-nographic`).
    #[must_use]
    pub const fn headless(workspace: &'a Path, profile: P) -> Self {
        Self::with_display(workspace, profile, QemuDisplayMode::Headless)
    }
}

impl<P: ArtifactProfile> Task for QemuX86Machine<'_, P> {
    fn perform(&self) -> Result<(), String> {
        let ovmf = OvmfFirmwareLocator::standard().locate()?;
        let esp =
            self.profile
                .binary_path(self.workspace, "x86_64-unknown-none", "badger-uefi-esp.img");
        if !esp.exists() {
            return Err(format!(
                "missing UEFI ESP image `{}` (run `cargo xtask esp-image` first)",
                esp.display()
            ));
        }
        let args = QemuX86Args::new(&ovmf, &esp, self.display).as_args();
        DynamicProcess::new(self.workspace, "qemu-system-x86_64", args).perform()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qemu_x86_args_wire_q35_ovmf_intel_iommu_and_profile_display_mode() {
        let ovmf = Path::new("/usr/share/OVMF/OVMF_CODE.fd");
        let esp = Path::new("/workspace/target/x86_64-unknown-none/debug/badger-uefi-esp.img");

        let gui_args: Vec<String> = QemuX86Args::new(ovmf, esp, QemuDisplayMode::Graphical)
            .as_args()
            .into_iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect();
        assert!(gui_args.contains(&String::from("q35,kernel-irqchip=split")));
        assert!(gui_args.contains(&String::from("intel-iommu,intremap=on")));
        assert!(gui_args.contains(&String::from("qemu64,+pcid")));
        assert!(gui_args.contains(&String::from(
            "if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE.fd"
        )));
        assert!(gui_args.contains(&String::from(
            "if=ide,format=raw,file=/workspace/target/x86_64-unknown-none/debug/badger-uefi-esp.img"
        )));
        assert!(gui_args.contains(&String::from("-vga")));
        assert!(gui_args.contains(&String::from("std")));
        assert!(!gui_args.contains(&String::from("-nographic")));

        let headless_args: Vec<String> = QemuX86Args::new(ovmf, esp, QemuDisplayMode::Headless)
            .as_args()
            .into_iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect();
        assert!(headless_args.contains(&String::from("-nographic")));
        assert!(!headless_args.contains(&String::from("-vga")));
    }

    #[test]
    fn ovmf_locator_returns_descriptive_error_when_no_candidates_exist() {
        let locator = OvmfFirmwareLocator::new(&["/nonexistent/ovmf/OVMF_CODE.fd"]);
        let err = locator.locate().unwrap_err();
        assert!(err.contains("OVMF"));
    }

    #[test]
    fn transcript_detects_ready_milestone_only_when_el1_caps_and_ok_are_present() {
        let desktop = DesktopDeviceProfile::new();
        let mut transcript = BootTranscript::new(&desktop);
        transcript.append(b"Badger OS - AArch64 Desktop Profile\r\n");
        transcript.append(
            b"[FDT  ] Board 'linux,dummy-virt' (CPUs=4, RAM=0x40000000..0x48000000 (128 MiB), reserved=1, devs=8, virtio=32)\r\n",
        );
        transcript.append(
            b"[VIRTIO] Self-test ok: VirtIO-Blk (128 sectors R/W) & VirtIO-Net (52:54:00:12:34:56) + 3-tier NetCap verified\r\n",
        );
        transcript.append(
            b"[GFX  ] Self-test ok: VirtIO-GPU (640x480, dirty-rect scanout, 2 flushes) & VirtIO-Input (1x CapsLock+WASD) verified\r\n",
        );
        transcript.append(
            b"[INIT ] Root Capability Authority verified (3 services from declarative manifest, sealed)\r\n",
        );
        transcript.append(
            b"[FDT  ] Peripherals: UART=0x09000000..0x09001000 (IRQ 33), GICD=0x08000000..0x08010000, GICC=0x08010000..0x08020000, Timer=PPI 30\r\n",
        );
        transcript.append(b"[TRAP ] VBAR_EL1 installed at 0xffff000040083800\r\n");
        transcript.append(b"[MMU  ] 4-level VMSAv8-64 active (TTBR1=0x400a9000)\r\n");
        transcript.append(
            b"[MMU  ] Self-test ok: TTBR1 W^X + guard page & TTBR0 ASID isolation verified\r\n",
        );
        transcript
            .append(b"[GIC  ] GICv2 active (dist=0xffff000008000000..0xffff000008010000)\r\n");
        transcript.append(b"[TRAP ] Self-test ok: SVC sync trap & GICv2 SGI 0 -> EOI verified\r\n");
        transcript.append(
            b"[TIME ] ARM Generic Timer active (PPI 30, freq=62500000 Hz, quantum=10000000ns, EL0 gated)\r\n",
        );
        transcript.append(
            b"[TIME ] Self-test ok: CNTP PPI 30 -> VBAR_EL1 -> TimerTick & MonotonicClock verified\r\n",
        );
        transcript.append(
            b"[SCHED] EL0 context bank active (64 domains, 832B GPR+SIMD frames, IRQs unmasked in EL0t)\r\n",
        );
        transcript.append(
            b"[SCHED] Self-test ok: EL0 preemption, ASID context switch, CPU/RAM quotas & TimerCap trap verified\r\n",
        );
        transcript.append(
            b"[IPC  ] Self-test ok: 6-word EL0 Call/Reply + zero-copy Move unmap & Freeze share verified\r\n",
        );
        transcript.append(
            b"[APP  ] Self-test ok: 2 isolated EL0 Rust processes exchanged 6-word RPC & zero-copy Move 4 KiB EnvelopePage\r\n",
        );
        transcript.append(b"[DRV  ] PL011 EL0 driver active: MmioCap + SPI 33 IrqCap verified\r\n");
        transcript.append(
            b"[DRV  ] Self-test ok: EL0 PL011 driver MmioCap mapping, SPI 33 IrqCap delivery & cleanup verified\r\n",
        );
        transcript.append(b"[CPU ] Architecture aarch64 active in EL1\r\n");
        transcript.append(b"[CAPS] ASID: 16-bit hardware | IOMMU: absent\r\n");
        assert_eq!(transcript.verdict(), BootVerdict::Incomplete);

        transcript.append(b"[OK  ] Kernel up and running (idle loop).\r\n");
        assert_eq!(transcript.verdict(), BootVerdict::Ready);
    }

    #[test]
    fn transcript_flags_kernel_panic_immediately() {
        let desktop = DesktopDeviceProfile::new();
        let mut transcript = BootTranscript::new(&desktop);
        transcript.append(b"[PANIC] assertion failed\r\n");
        assert_eq!(transcript.verdict(), BootVerdict::Panicked);
    }
}
