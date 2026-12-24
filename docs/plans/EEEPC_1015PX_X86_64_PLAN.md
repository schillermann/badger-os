# Hardware-Bring-Up-Plan: Badger OS (Bare-Metal `x86_64`, ohne Linux) auf Asus Eee PC 1015PX

**Ziel:** Badger OS nativ (**reines Bare-Metal 64-bit `x86_64`, ohne Linux**) auf dem vorhandenen **Asus Eee PC 1015PX** (Intel Atom N570 `x86_64`, 2 GiB RAM, Legacy BIOS, ACPI v2, AHCI, `1024×600`) booten und produktiv nutzbar machen – **mit 0 % 32-bit-Altlasten** und direkter Wiederverwendung des bestehenden [`adapter-x86_64`](../../kernel/adapters/x86_64) sowie [`badger-x86_64`](../../kernel/adapters/x86_64-hal).

**Verbindliche Leitprinzipien:** [`docs/PRINCIPLES.md`](../PRINCIPLES.md) (`G1`–`G5`, `R1`–`R16`), [`docs/DECISIONS.md`](../DECISIONS.md) und [`AGENTS.md`](../../AGENTS.md).

---

## 0. Warum dieser Hardware-Fund optimal ist (0 % 32-bit-Ballast!)

Die ausgelesenen Live-Daten vom **Asus Eee PC 1015PX** zeigen, dass **kein 32-bit-Port nötig ist**:

* **Echte 64-bit-CPU (`lm`):** Intel Atom N570 (`x86_64`, Dual-Core / 4 Threads, `nx`, `apic`, `constant_tsc`, `sse2`) → bestehender `x86_64`-Kernel, `ELF64` und `badger-abi::X86_64Gate` passen 1:1.
* **ACPI v2 (`RSDP v02` an `0xFBE90`) + `MADT` + `IOAPIC` (`0xFEC00000`, GSI 0–23) + `MCFG` + `HPET` + `FACP`:** Passt direkt zu [`badger-x86_64::acpi`](../../kernel/adapters/x86_64-hal/src/acpi.rs) und [`badger-x86_64::apic`](../../kernel/adapters/x86_64-hal/src/apic.rs) (kein 8259-PIC/PIT-Treiber nötig!).
* **Echter 64-bit-SATA-AHCI-Modus aktiv (`8086:27c1`, AHCI 1.1, 64-bit DMA):** Kein Legacy-ATA-PIO nötig – `drivers/ahci` zahlt direkt auf [Plan 05](05_HARDWARE_SMP_NETWORK_MEDIA.md) ein!
* **Einzige Hürde gegenüber QEMU OVMF:** Das Gerät bootet über **Legacy BIOS** statt UEFI (und hat kein Intel VT-d / kein PCID / keinen COM1-Port). Ein dünner **Limine-Boot-Shim (`boot/limine-x86_64`)** löst Legacy-BIOS-Boot, 64-bit Long Mode und `1024×600`-Linear-Framebuffer sauber an der äußersten Grenze (`G5`), ohne 16-bit-Code im OS.

---

## Verifiziertes Hardware-Profil (Asus Eee PC 1015PX, BIOS `1401`)

| Subsystem | Echte Hardware-Daten (`1015PX`) | Nutzung in Badger OS |
| :--- | :--- | :--- |
| **CPU** | Intel Atom N570 @ 1.66 GHz (`x86_64`, 2C/4T, `lm`, `nx`, `apic`, `constant_tsc`, `sse2`) | Bestehender `adapter-x86_64` (`4-Level PML4` + `NX` `W^X`) |
| **PCID / VT-d** | Nicht vorhanden (kein `PCID`, kein ACPI `DMAR`) | Dynamisch erkennen → `AsidSupport::Absent` (`AsidCompensatedPlatform`) + `IommuSupport::Absent` (`#![forbid(unsafe_code)]`-Treiber) |
| **Firmware** | Legacy AMI BIOS `1401` (`08/30/2011`) | **Limine** Bootloader (Hybrid BIOS+UEFI) → `boot/limine-x86_64` |
| **RAM** | 2 GiB (`1.9 GiB` nutzbar) | Ausreichend für Compositor, EL0-Services & `badger-store` |
| **Display** | `1024×600` (Intel GMA 3150 `8086:a011`) | Linearer Framebuffer von Limine → direkt in `badger-x86_64::gop` + `badger-compositor` |
| **ACPI / IRQ** | `RSDP v02` (`0xFBE90`), `APIC`/MADT (`0x7F680390`), `IOAPIC[0]` (`0xFEC00000`, GSI 0–23), `HPET`, `MCFG`, `FACP` | Bestehendes `badger-x86_64::acpi` + `ApicIrqChip` + `ApicTimer` (8259-PIC nur einmalig maskieren) |
| **Eingabe** | `i8042` (`0x60`/`0x64`): AT-Tastatur (`IRQ 1`), Elantech-Touchpad (`IRQ 12`, PS/2-kompatibel) | `drivers/ps2` (`#![no_std]`, `#![forbid(unsafe_code)]`) |
| **Speicher** | Intel NM10/ICH7 SATA AHCI (`8086:27c1`, AHCI 1.1, 4 Ports, 64-bit) | `drivers/ahci` (`#![no_std]`, `#![forbid(unsafe_code)]`, `badger-dma`) → `badger-store` |
| **Optional (später)** | Ethernet `AR8152` (`1969:2062`), Wi-Fi `AR9285` (`168c:002b`), Audio `Intel HDA` (`8086:27d8`) | Isolierte EL0-Treiber analog zu [Plan 05](05_HARDWARE_SMP_NETWORK_MEDIA.md) |
| **Debug-Port** | Kein RS-232 COM1 | QEMU nutzt `COM1`; auf dem 1015PX liefert ein früher Framebuffer-Log/Panic-Streifen Diagnoseausgaben |

---

## Phase 1: `adapter-x86_64` für reale Consumer-Hardware ohne VT-d / PCID / COM1 härten

Bevor der Boot-Shim entsteht, bereiten wir den bestehenden [`adapter-x86_64`](../../kernel/adapters/x86_64/src/lib.rs) sauber auf echte Hardware vor (nützt allen realen `x86_64`-PCs, nicht nur dem 1015PX).

- [x] **Dynamische CPUID- & ACPI-Fähigkeitserkennung in `adapter-x86_64`:**
  - [x] **PCID (`CPUID.01H:ECX[17]`):** Statt fest `12`-bit PCID (`X86_64Cpu::from_acpi_topology(..., 12, ...)`), `pcid_bits` per CPUID lesen → `0` auf Atom N570 ergibt automatisch `AsidSupport::Absent` und aktiviert `AsidCompensatedPlatform` (TLB-Flush bei Domain-Wechsel).
  - [x] **IOMMU (`DMAR`/`IVRS`):** Wenn `topology.iommu_vendor()` `None` liefert (kein Intel VT-d auf NM10), sauber `IommuSupport::Absent` an `HardwareCapabilities` melden (erzwingt `DriverAdmissionPolicy::RequireVerifiedSafeRust`), statt pauschal `IommuVendor::IntelVtd` anzunehmen.
- [x] **Legacy-8259-PIC einmalig maskieren:**
  - [x] Kleiner einmaliger Init-Schritt im APIC-Bring-up (Ports `0x21` & `0xA1` auf `0xFF` maskieren), damit Legacy-BIOS-IRQs den I/O APIC (`0xFEC00000`) nicht stören.
- [x] **HHDM-fähiger Adresszugriff (für Limine & UEFI gleichermaßen):**
  - [x] `AcpiMemory` und `MmioBus` in `adapter-x86_64` um einen konfigurierbaren `phys_offset: u64` ergänzen (`0` für 1:1-UEFI-Identity-Mapping, HHDM-Offset für Limine) – reine Parameterübergabe, keine Sonderpfade in `badger-core` oder `badger-x86_64`.
- [x] **COM1-freie Diagnose auf dem Framebuffer (`ScreenConsole`):**
  - [x] Kleines `FramebufferConsole` (`badger_core::Console`) in `badger-x86_64` (nutzt bestehenden 5×9-Font aus `badger-compositor`), um bei Panics oder im Boot-Diagnosemodus Statuszeilen sichtbar aufs `1024×600`-Display zu schreiben.
- [ ] **Verifikation Phase 1:**
  - [ ] `cargo test`, `cargo xtask policy` und `cargo xtask smoke-x86_64` (QEMU `q35` + OVMF) bleiben 100 % grün. *(Host-Suite, `cargo xtask policy` & `cargo xtask lint` grün; `smoke-x86_64` ausstehend auf Host mit `qemu-system-x86_64` + `ovmf`)*

---

## Phase 2: Limine-Boot-Shim (`boot/limine-x86_64`) & Bootfähiges USB-Image (Meilenstein 1: Erstes Bild am 1015PX!)

Mit **Limine** bootet dasselbe 64-bit-ELF direkt aus dem Legacy BIOS des 1015PX in den 64-bit Long Mode – **ohne eine Zeile 16-bit- oder 32-bit-Code**.

- [ ] **Host-Werkzeuge installieren:**
  ```bash
  sudo apt update
  sudo apt install qemu-system-x86 xorriso mtools git
  ```
- [x] **Boot-Crate anlegen (`boot/limine-x86_64`, analog zu [`boot/uefi-x86_64`](../../boot/uefi-x86_64)):**
  - [x] Limine-Protokoll-Requests definieren (Base Revision, `StackSizeRequest` 256 KiB, `FramebufferRequest`, `RsdpRequest`, `MemmapRequest`, `HhdmRequest`).
  - [x] Dünner `ffi.rs`-Adapter übersetzt die Limine-Responses über `#![forbid(unsafe_code)]` `badger_x86_64::LimineBootSnapshot` in das bestehende immutable `badger_x86_64::UefiBoot` + `phys_offset` und ruft direkt `adapter_x86_64::badger_x86_entry` auf.
  - [x] ADR-005 Profil-Isolation beibehalten (`profile-desktop` vs. `profile-headless`, `R13`).
- [x] **Linker-Skript (`targets/x86_64-limine.ld`):**
  - [x] Higher-Half-Kernel-Layout (`-2 GiB`, `0xFFFFFFFF80000000`), 4-KiB-Ausrichtung und explizite `PT_LOAD`-`PHDRS` für `.limine_requests` (`RW`), `.text` (`RX`), `.rodata` (`R`), `.data`/`.bss` (`RW`).
- [x] **`xtask`-Automation (`xtask/src/`):**
  - [x] `cargo xtask build-limine-x86_64` (und `build-limine-x86_64-headless`)
  - [x] `cargo xtask eeepc-usb-image`: Baut ein bootfähiges Limine-Hybrid-ISO (`target/badger-eeepc-1015px.iso`, BIOS + UEFI) mit `limine.conf`:
    ```ini
    timeout: 2

    /Badger OS (Asus Eee PC 1015PX - x86_64)
        protocol: limine
        path: boot():/boot/badger-limine-x86_64.elf
        resolution: 1024x600x32
    ```
  - [x] `cargo xtask run-limine-x86_64` (`qemu-system-x86_64 -M q35 -m 1G -serial stdio -cdrom ...` im Legacy-BIOS-Modus ohne OVMF) + `cargo xtask smoke-limine-x86_64`.
- [ ] **QEMU-Vorabprüfung (Legacy BIOS → 64-bit Long Mode):**
  - [ ] `cargo xtask smoke-limine-x86_64` bestätigt: ACPI v2 `RSDP -> XSDT -> MADT` geparst, IOAPIC gefunden, `Microkernel` gebootet, `1024×600`-Compositor-Frame gerendert.
- [ ] **Echter Hardware-Test #1 (Asus Eee PC 1015PX):**
  - [ ] Image auf USB-Stick schreiben (`/dev/sdX` vorher mit `lsblk` prüfen!):
    ```bash
    sudo dd if=target/badger-eeepc-1015px.iso of=/dev/sdX bs=4M status=progress oflag=sync
    ```
  - [ ] Am 1015PX beim Start `ESC` drücken → USB-Stick wählen.
  - [ ] **Erfolgskriterium:** Limine startet aus dem Legacy BIOS, springt in den 64-bit-Adapter, liest `RSDP v02` (`0xFBE90`) + `MADT`, und rendert den Badger-OS-Desktop-Frame scharf in **`1024×600`** auf dem Eee-PC-Display!

---

## Phase 3: Live-IDT, APIC-Timer-Kalibrierung & `drivers/ps2` (Meilenstein 2: Interaktiver Desktop am 1015PX!)

- [x] **Live-x86_64-IDT & Interrupt-Dispatcher in `adapter-x86_64`:**
  - [x] Assembly-Trap-Stubs für CPU-Exceptions (`#DE`, `#UD`, `#DF`, `#GP`, `#PF`) und IOAPIC-IRQs (`32..56`) mit sauberem `iretq`, Lock-free PS/2-ISR-Ring und EOI an Local APIC (`trap.rs`).
  - [x] **APIC-Timer-Kalibrierung** gegen das vorhandene **HPET** (aus ACPI `HPET`-Tabelle, `HpetClock` + `ApicTimerCalibrator`) für exakte 100-Hz-Ticks (ohne PIT-Altlast!).
- [x] **`drivers/ps2` (`#![no_std]`, `#![forbid(unsafe_code)]`, wiederverwendbar auf allen Classic PCs):**
  - [x] `I8042Controller` über `PortBus` (Ports `0x60`/`0x64`), vollständig mit `FakePortBus`-Unit-Tests geprüft.
  - [x] **Tastatur (IRQ 1 / GSI 1):** AT-Set-1-Scancodes (inkl. `0xE0`-Extended-Keys, Pfeile, Modifier) → semantische Badger-OS-Events, DE/EN-Layout, ohne `CapsLock`-Altlast (`G5`).
  - [x] **Touchpad (IRQ 12 / GSI 12):** Standard-3-Byte-PS/2-Mauspakete für das `ETPS/2 Elantech Touchpad` (funktioniert im Standard-Reset-Modus ohne proprietären Treiber!) → Mauszeiger & Klicks.
- [x] **Interaktiver Desktop-Event-Loop in `adapter-x86_64`:**
  - [x] Anbindung an `badger-workspace`, `badger-intent`, `badger-text`, `badger-calc`, `badger-ps2` und `badger-compositor` (`desktop.rs`, mit `DirtyTrackedFramebuffer` + 12×12-Saved-Patch-Cursor-Sprite für flüssige Framerate).
- [ ] **Echter Hardware-Test #2 (Asus Eee PC 1015PX):**
  - [ ] Tastatur reagiert flüssig (Tippen, Intent-Overlay, Split-View, Rechner, Notizen).
  - [ ] Elantech-Touchpad bewegt Cursor und klickt zuverlässig.

---

## Phase 4: Ring-3-Isolation (`syscall`/`sysret`) & `ELF64`-User-Space-Apps (Meilenstein 3)

Vollständige Aktivierung des Microkernel-Sicherheitsmodells (`R1`, `R2`, `R4`, `R5`) auf `x86_64` mit unverändertem [`badger-abi::X86_64Gate`](../../abi/src/gate.rs) (reine 64-bit-Register-IPC!).

- [x] **`syscall` / `sysret` MSR-Setup (`LSTAR`, `STAR`, `SFMASK`, `EFER.SCE`) & Ring-3-TSS (`RSP0`) in `adapter-x86_64`:**
  - [x] 64-bit-Register-IPC (6×64-bit Payload + 2×64-bit Meta) direkt an `badger-core::Microkernel` ohne Speicher-Kopie.
  - [x] `#PF`-Handler liefert `KernelEvent::PageFault` (mit `CR2` & Error-Code) an `badger-core`.
- [x] **User-Space-`ELF64`-Apps für `x86_64-unknown-none`:**
  - [x] `targets/user-x86_64.ld` anlegen (`W^X`-getrennte `RX`/`R`/`RW`-Segmente).
  - [x] `apps/ipc-client`, `apps/ipc-server`, `apps/calc`, `apps/text` und `drivers/ps2` als isolierte Ring-3-`ELF64`-Binaries bauen und über `badger_core::elf` (`ElfMachine::X86_64`) laden (`cargo xtask build-user-x86_64 --release`).
- [ ] **Verifikation Phase 4 (QEMU + 1015PX; deterministische Host-Verifikation in `adapter-linux-sim` grün):**
  - [ ] Zwei isolierte Ring-3-Prozesse tauschen erfolgreich Register-IPC + Zero-Copy `Move`/`Freeze`-Pages aus.
  - [ ] `W^X`- / `Frozen`-Verletzungen lösen zuverlässig `#PF` aus und isolieren den Fehler auf den betroffenen Prozess.

---

## Phase 5: Persistenter Speicher mit `drivers/ahci` (`8086:27c1`) → `badger-store` (Meilenstein 4)

Da der 1015PX bereits im echten **64-bit-AHCI-Modus (`AHCI 1.1`)** läuft und ACPI `MCFG` besitzt, bauen wir direkt den zukunftssicheren AHCI-Treiber aus [Plan 05](05_HARDWARE_SMP_NETWORK_MEDIA.md#L32) (100 % wiederverwendbar auf modernen 64-bit-PCs!).

> **Wichtiger Sicherheitshinweis vor Schreibtests am 1015PX:** Vor dem ersten Schreibzugriff auf die interne SATA-Platte entweder das aktuelle Linux sichern oder explizit auf eine **dedizierte leere Test-Partition (fester Start-LBA-Offset)** bzw. eine Ersatz-SSD schreiben!

- [x] **PCIe-ECAM-Scanner (`MCFG` aus ACPI) in `badger-x86_64`:**
  - [x] Findet Bus `00:1f.2` (`Class 0x01`, `Subclass 0x06`, `ProgIF 0x01`, Vendor/Device `8086:27c1`) und liest `BAR5` (`ABAR`).
- [x] **Treiber-Crate `drivers/ahci` (`#![no_std]`, `#![forbid(unsafe_code)]` gegen `badger-dma`, `R3`):**
  - [x] Implementiert `badger_store::BlockDevice` (4-KiB-Sektor-/Block-Reads & Writes via HBA-Port-Command-List, Received-FIS und PRDTs über `DmaBuf` ↔ `InFlightDma`) inkl. `PartitionedBlockDevice` (fester Start-LBA-Offset).
  - [x] Deterministische Host-Tests gegen `FakeAhciMmio` + QEMU-`q35`-AHCI-Disk-Args (`QemuLimineX86Args::with_ahci_disk` mit `-drive file=badger-store.img,if=none,format=raw,id=disk -device ide-hd,drive=disk,bus=ide.0`).
  - [x] DMA-Quarantäne bei Treiber-Crash testen (`R3`, `QuarantinedDma` + `DeviceResetProof`).
- [x] **Anbindung an `services/storage` (`badger-store`):**
  - [x] CoW-Merkle-Store + A/B-Superblock + verschlüsselte User-Realms (`ChaCha20-Poly1305`) + Group-Commits + Power-Loss-Recovery ohne `fsck` Ende-zu-Ende verifiziert (read-only `MCFG`/AHCI-Discovery im Live-Boot-Pfad von `adapter-x86_64`).
- [ ] **Echter Hardware-Test #3 (Power-Loss-Test am 1015PX):**
  - [ ] Notiz anlegen & speichern → Strom weg (Hard Power-Off) → neu booten → Daten sind ohne `fsck` konsistent erhalten.

---

## Phase 6: 1015PX-Alltagstauglichkeit & optionale Hardware-Ausbaustufen

- [x] **Echte Uhrzeit & Power-Management:**
  - [x] Uhrzeit aus RTC (`CmosRtc` Ports `0x70`/`0x71`, `HH:MM`) in die Status-Leiste einspeisen.
  - [x] Sauberes Herunterfahren über ACPI `FACP` (`PM1a_CNT` + DSDT `_S5_`) und sauberer Neustart über ACPI-Reset (`RESET_REG`) / `0xCF9` (`AcpiPowerController`, `Ctrl+Alt+P`/`R` sowie Intent `poweroff`/`reboot`).
- [x] **Policy- & CI-Integration (`xtask/src/policy.rs`, `xtask/src/cargo.rs`):**
  - [x] `boot/limine-x86_64`, `drivers/ps2` und `drivers/ahci` in `cargo xtask policy` (`#![no_std]`, `#![forbid(unsafe_code)]`, `badger-dma`) und `x86_64-unknown-none`-Clippy/Check-Gates aufgenommen.
- [ ] **Optionale spätere Ausbaustufen auf demselben 1015PX (zahlen alle direkt auf [Plan 05](05_HARDWARE_SMP_NETWORK_MEDIA.md) ein):**
  - [ ] **SMP (2 Kerne / 4 Threads):** APIC INIT/SIPI für die 4 logischen Atom-N570-CPUs aus `MADT`.
  - [ ] **Netzwerk:** Isolierter EL0-Treiber für `Qualcomm Atheros AR8152` Ethernet (`1969:2062`) oder `AR9285` Wi-Fi (`168c:002b`) unter 3-Tier-`NetCap`.
  - [ ] **Audio:** Capability-gegateter EL0-Treiber für `Intel HDA` (`8086:27d8`) über `MediaBroker`.

---

## Definition of Done (Abnahme-Checkliste)

- [x] `cargo xtask policy`, `cargo test` und `cargo clippy --workspace --all-targets -- -D warnings` (inkl. `x86_64-unknown-none`) bestehen ohne Warnungen.
- [ ] `cargo xtask smoke-x86_64` (UEFI) **und** `cargo xtask smoke-limine-x86_64` (Legacy BIOS → 64-bit) bestehen in QEMU (auf Host mit `qemu-system-x86_64` + `OVMF` + `xorriso` ausführen).
- [x] `badger-core` und `badger-abi` bleiben 100 % 64-bit-nativ und frei von 32-bit-Altlasten.
- [ ] **Live-Abnahme auf dem Asus Eee PC 1015PX (ohne Linux):**
  - [ ] Bootet vom USB-Stick über Legacy BIOS → Limine direkt in 64-bit Long Mode (`adapter-x86_64`).
  - [ ] Liest reales ACPI v2 (`RSDP 0xFBE90` → `XSDT` → `MADT`) und nutzt `IOAPIC` (`0xFEC00000`) + `ApicTimer`.
  - [ ] Rendert den Badger-OS-Desktop flüssig in nativen `1024×600`.
  - [ ] Tastatur und Elantech-Touchpad (`drivers/ps2`) funktionieren zuverlässig.
  - [ ] Isolierte Ring-3-Apps (`ELF64`) kommunizieren über `X86_64Gate` + `badger-core`.
  - [ ] `drivers/ahci` + `badger-store` speichern Daten stromausfallsicher auf der SATA-Platte.
