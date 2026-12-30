# Raspberry Pi Zero Rev 1.3 (BCM2835 ARMv6) – Badger Arcade TV-Desktop & HDMI-Bring-Up

Dieses Dokument protokolliert Architektur, Umsetzungsstand und nächste Schritte für den **TV-Konsolen-Desktop** (**Badger Arcade**, `badger-console`) auf dem **Raspberry Pi Zero Rev 1.3** (`BCM2835`, 32-Bit ARMv6) mit HDMI-Ausgabe an einen Fernseher.

Alle Komponenten folgen [`PRINCIPLES.md`](../PRINCIPLES.md) (`R3`, `R8`, `R10`, `R13`, `R14`, `R15`, `R16`) und [`AGENTS.md`](../../AGENTS.md).

---

## Status-Übersicht

| Phase | Bereich | Status | Verifikation |
| :--- | :--- | :--- | :--- |
| **Phase 1** | Hardware-unabhängiger Badger-Arcade-Desktop (`services/console`) | **Fertig** (`e385a36`) | 4 Unit-/Pixel-Tests, `cargo xtask verify-host` & `policy` grün |
| **Phase 2** | BCM2835 Board-Profil & VideoCore HDMI-Framebuffer (`drivers/rpi`) | **Fertig** (`e385a36`) | 15 Unit-Tests inkl. `FakeMailbox` 720p Double-Buffering |
| **Phase 3** | Bare-Metal ARMv6 Adapter (`kernel/adapters/rpi-zero`) & `xtask build-rpi-zero` | **Fertig** (`e385a36`) | `kernel.img` (64 KiB) + Live-Boot in `qemu-system-arm -M raspi0` (`1280×720` HDMI) |
| **Phase 4** | DWC2 USB-OTG Host-Treiber & HID-Gamepads (`drivers/usb-dwc2`) | **Fertig** | `FakeDwc2Bus` Host-Tests + QEMU `raspi0` DWC2-Host-Init & `verify-host` grün |
| **Phase 5** | TV-Feinschliff, Performance-Profil & Real-Hardware-Test am Fernseher | **Offen (nächster Schritt)** | SD-Karten-Boot auf Pi Zero Rev 1.3 + OTG-Gamepad |

---

## Checkliste

### Phase 1: Badger Arcade TV-Desktop (`services/console`)
- [x] Reines `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap Crate `badger-console` (`services/console`) angelegt und in `xtask/src/policy.rs` (`SAFE_NO_STD_CRATES`) registriert.
- [x] Schwarzer OLED-Hintergrund (`#000000`), blauer Akzentrahmen für selektierte Kachel, Header mit Gamepad-Status & Footer mit Steuerungshinweisen (`ConsoleCompositor`).
- [x] Prozedurale Zero-Heap-Cover-Art (`BuiltinCoverArt`) für **Badger Maze** und **Bomber Badger**.
- [x] **3 echte Spiel-Screenshots** pro selektierter Kachel (`GamePreviewReel`), deterministisch aus `BadgerMazeSession` und `BomberBadgerSession` erzeugt und beim Kachel-Wechsel aktualisiert.
- [x] Vollbild-Spielmodus mit zentriertem Seitenverhältnis + Rückkehr per `Start + Select` (Gamepad) oder `Esc`.
- [x] Deterministische Unit- & Pixel-Snapshot-Tests (`cargo test -p badger-console`).

### Phase 2: BCM2835 & VideoCore HDMI-Framebuffer (`drivers/rpi`)
- [x] `RpiModel::PiZero` und `BoardProfile::pi_zero()` (`BCM2835`, Peripherie `0x2000_0000`, Mailbox `0x2000_B880`, UART0 `0x2020_1000`, DMA-Bus-Alias `0x4000_0000`).
- [x] VideoCore-Framebuffer-Tags in `drivers/rpi/src/mailbox.rs` (`AllocateBuffer`, `SetPhysicalSize`, `SetVirtualSize`, `SetDepth`, `SetPixelOrder`, `GetPitch`, `SetVirtualOffset`, `BlankScreen`) + Multi-Tag-Unterstützung in `FakeMailbox`.
- [x] `drivers/rpi/src/framebuffer.rs`: `HdmiFramebufferRequest`, `HdmiFramebufferInfo` (inkl. Bus-zu-ARM-Adressmaskierung `& 0x3FFF_FFFF`), `VideoCoreDisplay::allocate` & `set_virtual_offset`.

### Phase 3: Bare-Metal ARMv6 Kernel-Adapter (`kernel/adapters/rpi-zero`)
- [x] Linker-Skript `targets/raspi-zero-armv6.ld` (Load-Adresse `0x0000_8000`, 256 KiB Stack, `--nmagic`).
- [x] `kernel/adapters/rpi-zero`: ARMv6-Boot-Shim (`_start`), MMIO + DMB/DSB, PL011 UART0, 1-MHz-System-Timer, 16-Byte-aligned `StaticSlotMailbox`, `VideoCoreHdmiFb` (BGR/RGB + Double-Buffering).
- [x] `cargo xtask build-rpi-zero --release` erzeugt `target/badger-rpi-zero/kernel.img` und `target/badger-rpi-zero/config.txt` (720p60 HDMI-TV-Defaults).
- [x] Live-Boot in `qemu-system-arm -M raspi0` verifiziert:
  - `[badger-rpi-zero] HDMI ready: 1280x720 (virtual_h=1440, pitch=5120B, phys=0x1c100000, order=Bgr)`
  - `[badger-rpi-zero] Badger Arcade rendered`

### Phase 4: DWC2 USB-OTG Host-Treiber & USB-Gamepads (`drivers/usb-dwc2`)
- [x] Reines `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap Crate `drivers/usb-dwc2` (`badger-usb-dwc2`), registriert in `xtask/src/policy.rs`.
- [x] Synopsys DWC2 Host-Mode-Initialisierung (`0x2098_0000` auf BCM2835) + VideoCore `SetPowerState(UsbHcd, On)`.
- [x] Root-Port-Reset, Low/Full/High-Speed-Erkennung, Control-Transfers (`GET_DESCRIPTOR`, `SET_ADDRESS`, `SET_CONFIGURATION`, `GET_HID_REPORT_DESCRIPTOR`) und Interrupt-IN-Polling im PIO/Slave-FIFO-Modus.
- [x] HID-Gamepad-Report-Dekodierung (Hama Black Force & Standard-USB-HID-Gamepads via geteiltem `badger-usb-hid` `GamepadReportLayout`/`UsbHidGamepad` → `badger_compositor::GamepadState`, ohne xHCI-Abhängigkeit).
- [x] Deterministische `FakeDwc2Bus`-Tests auf dem Host + Integration in `kernel/adapters/rpi-zero` (in `qemu-system-arm -M raspi0` verifiziert: `USB HCD power state=0x1`, DWC2 Core-Init & Root-Port-Erkennung grün).

### Phase 5: TV-Feinschliff, Spielstände (`badger-store`) & Hardware-Test
- [x] Performance-Profil (`640×360` Double-Buffering als Default für 2×/3× VideoCore-HVS-Hardware-Skalierung auf 720p/1080p TV; optional `fb-540p` / `fb-720p` Features) + USB-Gamepad-Hot-Plug (`Dwc2GamepadDriver::check_hotplug`).
- [x] Einheitliches Badger-Maze-Arcade-HUD (`304×360`, oben `SCORE`/`PUNKTE`, `HIGH SCORE`, `LVL`, `LIVES`/`LEBEN`), Game-Over-Namenseingabe (Gamepad + Tastatur) und Top-5 Hall of Fame identisch in TV- und x86_64-Desktop-Modus (`apps/badger-maze`).
- [x] Crash-sichere Per-Game-Persistenz über `badger-store` (`ConsoleGameStore` in `services/console/src/storage.rs` + `LocalAppHost` in `services/desktop/src/apps.rs`) mit eigener `RootId` pro Spiel (`0x0003_0001` = Badger Maze, `0x0003_0002` = Bomber Badger, fortlaufend `0x0003_xxxx`) und MBR-Partitionstyp `0xBA` (`BADGER_STORE_MBR_TYPE`) auf der Pi-Zero-SD-Karte.
- [ ] Hardware-Test auf dem echten **Raspberry Pi Zero Rev 1.3** am HDMI-Fernseher mit Micro-USB-OTG-Adapter & USB-Gamepad.

---

## SD-Karten-Anleitung (Raspberry Pi Zero Rev 1.3)

0. Einmalige Toolchain-Voraussetzungen (`armv6-none-eabi` ist ein Rust-Tier-3-Target ohne vorgefertigtes `core` und nutzt `-Z build-std`):
   ```bash
   rustup component add rust-src llvm-tools
   cargo install cargo-binutils
   ```
1. Image bauen:
   ```bash
   cargo xtask build-rpi-zero --release
   ```
2. Partitionierung der microSD-Karte (MBR):
   - **Partition 1 (FAT32, Typ `0x0C`)** — Raspberry-Pi-Boot-Partition mit:
     - Raspberry-Pi-Firmware: `bootcode.bin`, `start.elf`, `fixup.dat`
     - `target/badger-rpi-zero/kernel.img`
     - `target/badger-rpi-zero/config.txt`
   - **Partition 2 (optional, Typ `0xBA`, z. B. 1–16 MiB)** — dedizierte `badger-store`-Partition für crash-sichere Spielstände (High Scores, Fortschritte). Sie wird beim ersten Start automatisch mit A/B-Superblocks formatiert; fehlt sie, läuft Badger Arcade sauber mit In-RAM-High-Scores weiter.
     - Jedes Spiel erhält eine eigene isolierte `RootId` im `badger-store`-Katalog (`0x0003_0001` Badger Maze, `0x0003_0002` Bomber Badger, weitere Spiele `0x0003_xxxx` — identisch zum x86_64-Desktop-Modus).
3. Mini-HDMI an den Fernseher anschließen und Pi Zero starten.
