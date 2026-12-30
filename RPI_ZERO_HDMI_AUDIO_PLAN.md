# Raspberry Pi Zero Rev 1.3 – HDMI-Audio-Plan (Badger Arcade / Badger Maze)

Dieses Dokument plant die Umsetzung von **bare-metal HDMI-Audio (48 kHz, 16-Bit Stereo PCM über IEC 60958)** für **Badger Arcade** (`badger-console`) und **Badger Maze** (`badger-maze`) auf dem **Raspberry Pi Zero Rev 1.3 (`BCM2835`, ARMv6)**.

Alle Komponenten folgen [`docs/PRINCIPLES.md`](docs/PRINCIPLES.md) (`R3`, `R8`, `R10`, `R13`, `R14`, `R15`, `R16`) und [`AGENTS.md`](AGENTS.md):
- `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap in `drivers/rpi` und `services/console`.
- Dünne, isolierte `unsafe`-DMA-/MMIO-Brücke ausschließlich in `kernel/adapters/rpi-zero`.
- Deterministische Host-Tests über `FakeMmioBus` und `FakeHdmiAudioRing`.

---

## Ausgangslage

- **Badger Maze** besitzt bereits einen 48-kHz-Stereo-Synthesizer ([`BadgerMazeSynth`](apps/badger-maze/src/sound.rs)), der über [`badger_abi::AudioSource`](abi/src/audio.rs) (`BadgerMazeSession::mix_stereo_i16`) PCM-Samples erzeugt.
- Auf dem **Raspberry Pi Zero Rev 1.3** fehlen derzeit:
  1. Ein BCM2835-HDMI-Audio-Treiber (MAI + IEC 60958 + Audio InfoFrame + ACR/CTS + zyklischer Ping-Pong-DMA über `DREQ 17`).
  2. Die `AudioSource`-Weiterleitung in [`ConsoleSession`](services/console/src/session.rs).
  3. Das zyklische Audio-Pumping in [`kernel/adapters/rpi-zero/src/main.rs`](kernel/adapters/rpi-zero/src/main.rs).
  4. `hdmi_drive=2` in [`RPI_ZERO_CONFIG_TXT`](xtask/src/cargo.rs), damit HDMI-Monitore sicher im HDMI-Audio-Modus statt DVI-Fallback betrieben werden.

---

## Architektur-Überblick

```text
BadgerMazeSession (48 kHz Stereo i16 PCM)
        │  impl AudioSource
        ▼
ConsoleSession (services/console)
        │  pump(&mut session) in Main-Loop (non-blocking, alle ~32 ms)
        ▼
BcmHdmiAudio (drivers/rpi/src/hdmi_audio.rs, #![forbid(unsafe_code)])
  ├─ Iec958Encoder (16-Bit Stereo → 32-Bit IEC958_SUBFRAME_LE + Parität + 192-Frame Channel Status)
  ├─ Audio InfoFrame (CEA-861, RAM-Packet Slot 4 @ HDMI+0x0490)
  ├─ Clock Recovery (N=6144, CTS aus Pixel-Clock; MAI_SMP N/M aus HSM-Clock 163.68 MHz)
  └─ Cyclic Ping-Pong DMA Ring (2 × 1536 Frames = 2 × 32 ms, CB0 ↔ CB1, DREQ 17 → 0x7E80_8020)
        │
        ▼
StaticHdmiAudioRing (kernel/adapters/rpi-zero, 32-Byte-aligned + ARMv6 D-Cache Clean)
        │
        ▼
BCM2835 DMA Engine (Kanal 5, DREQ 17) ──▶ HD_MAI_DATA (0x7E80_8020) ──▶ HDMI-Ausgang
```

---

## Checkliste

### Phase 1: `drivers/rpi` – Hardware-Grundlagen (`BoardProfile`, `DMA`, `Mailbox`)
- [x] `badger-abi` als `#![no_std]`-Abhängigkeit in `drivers/rpi/Cargo.toml` eintragen.
- [x] `BoardProfile` (`drivers/rpi/src/board.rs`) um BCM2835/BCM2837 HDMI-Audio-Basisadressen (`vc4_hd_base`, `vc4_hdmi_base`, `vc4_hdmi_mai_data_bus_addr`) erweitern.
- [x] `Dreq::HdmiAudio = 17` in `drivers/rpi/src/dma.rs` ergänzen.
- [x] `ClockId::Core = 4` und `ClockId::Pixel = 9` in `drivers/rpi/src/mailbox.rs` ergänzen (für VideoCore `GetClockRate`).

### Phase 2: `drivers/rpi/src/hdmi_audio.rs` – Sicherer BCM2835 HDMI-Audio-Treiber
- [x] Register- & Bitfeld-Definitionen für BCM2835 VC4 `HD` (`0x2080_8000`) und `HDMI` (`0x2090_2000`) hinterlegen (`MAI_CTL`, `MAI_THR`, `MAI_FMT`, `MAI_DATA`, `MAI_SMP`, `MAI_CHANNEL_MAP`, `MAI_CONFIG`, `AUDIO_PACKET_CONFIG`, `RAM_PACKET_CONFIG/STATUS/START`, `CRP_CFG`, `CTS_0/1`).
- [x] Pure-Integer `Iec958Encoder` (48 kHz Consumer PCM, 192-Frame Channel-Status-Block, Even Parity, B-Frame Preamble `0xF`) implementieren.
- [x] Pure-Integer Clock-Helfer (`rational_best_approximation` für `MAI_SMP`, HDMI ACR `N=6144` + `CTS` aus Pixel-Clock) und CEA-861 Audio InfoFrame Builder implementieren.
- [x] Schmalen `HdmiAudioDmaRing`-Trait (`5` Methoden) und `BcmHdmiAudio` (`start`, `pump`, `set_volume`, `stop`) mit Ping-Pong-DMA-Synchronisation über `CONBLK_AD` implementieren.
- [x] Deterministische Host-Unit-Tests (`FakeMmioBus`, `FakeHdmiAudioRing`) für IEC 60958, Clock-Mathematik, InfoFrame, Init-Sequenz, Ping-Pong-Pumping und Stop schreiben.

### Phase 3: `services/console` – Audio-Weiterleitung
- [x] `impl AudioSource for ConsoleSession` in `services/console/src/session.rs` implementieren (delegiert an `ActiveGame::BadgerMaze` im Spielmodus ohne Modal, sonst Stille).
- [x] Unit-Test in `services/console/src/lib.rs` für Menü-Stille vs. laufendes Badger Maze (inkl. Pause-Modal-Mute) ergänzen.

### Phase 4: `kernel/adapters/rpi-zero` & `xtask` – Integration & Firmware-Konfiguration
- [x] `hdmi_drive=2` in `RPI_ZERO_CONFIG_TXT` (`xtask/src/cargo.rs`) setzen.
- [x] `StaticHdmiAudioRing` (32-Byte-aligned Ping-Pong-Buffer + 2 `DmaControlBlock`s + `armv6_dcache_clean_range`) in `kernel/adapters/rpi-zero/src/main.rs` anlegen.
- [x] Pixel-Clock über Mailbox (`ClockId::Pixel`, Fallback `74_250_000 Hz`) abfragen, `BcmHdmiAudio` beim Boot starten, in der Hauptschleife `hdmi_audio.pump(&mut session)` aufrufen und bei `POWER OFF` sauber `stop()` aufrufen.

### Phase 5: Verifikation
- [x] `cargo xtask verify-host` grün (`fmt`, `policy`, alle Host-Tests inkl. 22 `badger-rpi` & 13 `badger-console` Tests, `clippy -D warnings`).
- [x] `cargo xtask build-rpi-zero --release` + Hardware-Test auf dem Raspberry Pi Zero Rev 1.3 am HDMI-Monitor erfolgreich (Ton in Badger Maze + `SOUND`-Lautstärkeregler im Menü-Modal).
- [x] Checkliste in `RPI_ZERO_HDMI_AUDIO_PLAN.md` vollständig aktualisieren.
