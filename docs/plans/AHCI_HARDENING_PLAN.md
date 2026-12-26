# AHCI SATA – Hardening Plan (`badger-ahci` / `x86_64`)

Knapper, nicht-spekulativer Folgeplan auf Basis des Polling- & AHCI-1.1-Fixes (Commit `7e67fff`), ausgerichtet an [**PRINCIPLES.md**](../PRINCIPLES.md) (`G5`, `R3`, `R8`, `R15`, `R16`).

> Bewusst zurückgestellt als Technical Debt in [**BACKLOG.md**](../BACKLOG.md#technical-debt): IRQ-gesteuerter Betrieb & EL0-/Ring-3-Isolation des AHCI-Treibers (erst sinnvoll zusammen mit dem allgemeinen x86_64-Ring-3-Service-Bootstrap).

---

## Schritte (Keep It Simple)

### 1. Echte Zeitbasis für AHCI-Timeouts (statt Spin-Counter)
- [x] Schmalen, dyn-kompatiblen Clock-Trait (`NanoClock::now_ns(&self) -> u64`) per `&dyn` an `AhciPort` übergeben (`R15`, keine zusätzlichen Generic-Parameter) + deterministischen `FakeNanoClock` für Host-Tests (`R16`).
- [x] Auf `x86_64` **eine** einfache Hardware-Zeitquelle anbinden: vorhandene `HpetClock` via `HpetNanoClock` (MMIO, ohne ACPI-1.0-PM-Timer-/PIT-Altlast).
- [x] Feste Deadlines statt CPU-/MMIO-abhängigem Zähler: `500 ms` Quiesce, `10 s` I/O, `30 s` `FLUSH CACHE EXT`.

### 2. `COMRESET` + 1× Retry & 1-zeilige Fehlerdiagnose (für COM1-lose PCs)
- [x] `AhciFault::Timeout` um kompakten Register-Snapshot (`ci`, `tfd`, `is`, `ssts`) ergänzen.
- [x] Bei erstem `Timeout`: Port quiescen → `COMRESET` (`PxSCTL.DET=1` ≥ 1 ms → `0`, warten auf `DET=3`) → `DeviceResetProof` für `recover_after_reset` (`R3`) → maximal **1× Retry**, sonst Abbruch in Quarantäne.
- [x] Im grafischen Fehlerbildschirm (`InstallerView::PreFlightError` / `WriteError`) eine dezente, einzeilige technische Detailzeile (`InstallerDetail`) anzeigen (wichtig auf Geräten ohne COM1 wie dem Asus Eee PC Seashell).

### 3. Vorhandenes 4-KiB-Page-DMA im Installer nutzen
- [x] `AhciPort::read_page` / `write_page` (4 KiB = 8 Sektoren pro Kommando) im `DiskUpdater` (`write_boot_slot` / `verify_boot_slot`) über den schmalen `PageBlockDevice`-Pfad (`apply_paged`) mit 512-B-Fallback nutzen.
- [x] Reduziert die SATA-Kommandos auf einer 5400-RPM-HDD sofort um Faktor 8 (von > 130.000 auf ~16.000) ohne neue DMA-/PRDT-Komplexität.

---

## Verifikation
- [x] `cargo xtask verify-host` (`fmt`, `policy`, Host-/Simulations-Tests, `clippy -D warnings` inkl. `adapter-x86_64`)
- [ ] `cargo xtask eeepc-usb-image --release` + Live-Test auf Asus Eee PC Seashell (Fresh-Install & A/B-Update)
