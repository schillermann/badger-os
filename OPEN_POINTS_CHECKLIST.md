# Badger OS – Offene Punkte & Architektur-Vision

> **Hinweis:** Die aktiven, nach Abhängigkeiten geordneten Umsetzungs-Checklisten liegen jetzt unter [**docs/plans/README.md**](docs/plans/README.md) (`01`–`05`), abgeleitet aus [**docs/PRINCIPLES.md**](docs/PRINCIPLES.md). Diese Datei dient als ursprüngliche Sammel-Übersicht.

Konsolidierte Checkliste aller noch offenen Aufgaben aus [`DESKTOP_AUDIT_CHECKLIST.md`](DESKTOP_AUDIT_CHECKLIST.md), [`docs/BACKLOG.md`](docs/BACKLOG.md) und [`docs/I18N_PLAN.md`](docs/I18N_PLAN.md) – bereinigt um bereits umgesetzte Bausteine (OS-weite Versionierung in `badger-storage::version`, app-agnostisches `AutoSaveHost`, `SaveChromeHost`, nicht-destruktives Time-Travel `PreviousVersion`, `DeQwertzKeymap` & `Home`/`End`/`Delete`) – plus eine ehrliche Einschätzung, wie ich Badger OS weiterbauen würde, wenn ich komplett freie Hand hätte.

---

## 1. Offene Punkte (Checkliste)

### A. Desktop-Usability & Editor (`P1`)

- [ ] **`badger-text` im Desktop: Pufferlimit aufheben & Code-Modus + Live-Diagnostics anbinden**
  - Persistenz + Versionierung sind jetzt angebunden, aber `LocalAppHost` nutzt weiterhin fest `TextBuffer::<1024>` (1 KiB Limit), `DocumentKind::Prose` und `NullDiagnostics`.
  - Ziel: Größeres / chunk-basiertes Dokumentlimit, Code-Editing-Intent (`DocumentKind::Code` + `CodeLens`) und `BracketDiagnostics` (oder isolierter IPC-`DiagnosticSource`) live im Desktop.
- [ ] **`TextViewportUi`-Scrolling & Semantic-Zoom-Fenster korrigieren (`apps/text/src/ui.rs`)**
  - Aktuell berechnet `start_line` in rohen Zeilennummern statt in sichtbaren Zeilen; im Semantic Zoom (`Blocks`/`Outline`) kann der Cursor aus dem Fenster fallen, und im Detail-Modus springt der Viewport ab der Mitte bei jeder Zeile.
  - Ziel: Persistenter Scroll-Offset (ruhiges Scrolling erst am Rand) und Berechnung über tatsächlich sichtbare Zeilen.
- [ ] **Restliche Basistasten in Apps durchreichen (`drivers/virtio-input`, `badger-compositor`, `badger-text`)**
  - `Delete`, `Home`, `End` und `DE-QWERTZ` sind umgesetzt; `PageUp`, `PageDown` sowie `Tab` innerhalb von Apps (z. B. Einrückung / Code-Modus) fehlen noch.
- [ ] **Inline-Rich-Formatting & Diagnostic-Underlines (`badger-compositor`, `badger-text`)**
  - Optionale Inline-Emphasis-Spans (Fett/Kursiv) und per-Token-Diagnose-Unterstreichungen auf gewrappten `EditableLine`-Slices unter Wahrung der 4-KiB-`FrozenUiPage`-Invariante (ADR-001).

### B. Hardware-, Laufzeit- & Test-Hygiene (`P2`)

- [ ] **`NavSelfTest` von der produktiven Live-Session isolieren (`kernel/adapters/aarch64/src/desktop.rs`)**
  - `NavSelfTest` mutiert direkt die Live-`session` von `ActiveDesktop`, sodass Nutzer nach dem Boot im Zustand des Selbsttests (Split + offene Rail) landen statt in einer frischen Session.
  - Ziel: `NavSelfTest` wie `PowerSelfTest` auf einer isolierten Verifikations-Session laufen lassen.
- [ ] **Mehrere `virtio-input`-Geräte gleichzeitig unterstützen (Tastatur + Maus/Tablet)**
  - `bus.find_slot(VirtioDeviceKind::Input)` bindet aktuell nur das erste gefundene Input-Gerät.
  - Ziel: Alle `VirtioDeviceKind::Input`-Slots am FDT-Bus enumerieren und über einen kombinierten `InputSource`-Decorator pollen.
- [ ] **Echte `MonotonicClock` statt synthetischem `elapsed_ms += 10` nutzen**
  - `ActiveDesktop::poll_and_present` zählt aktuell pro Loop-Iteration `+10 ms` hoch, wodurch Rail-Peek- und `AutoSaveHost`-3s-Timeouts von der Polling-Frequenz abhängen.
  - Ziel: Den bereits laufenden ARM-Generic-Timer (`MonotonicClock` / `TimeSource`) direkt in `SharedClock` einspeisen.
- [ ] **Hardcodierte Telemetrie & Demo-Auto-Login ersetzen**
  - Uhrzeit (`"10:00"`), Datum (`"WED 09 DEC"`), Netz-/Akku-Status sind hardcodiert; der Boot loggt automatisch als `mario` / `b"password"` ein.
  - Ziel: Echte System-Provider (RTC/Clock, Power/Net) anschließen und im regulären Profil sauber hinter dem Trusted-Path-`RealmGate` starten.
- [ ] **Live-CI für `x86_64-unknown-uefi` (`smoke-x86_64`) & Real-Hardware-Verifikation**
  - CI-Runner mit `x86_64-unknown-uefi`, `qemu-system-x86_64` und OVMF ausstatten sowie echtes Booten in VirtualBox / Classic PC verifizieren.

### C. Architektur-, Sicherheits- & Altlasten-Abbau (`P3`)

- [ ] **Toten Legacy-Code aus dem alten `CapsLock`-/`Alt+A/D`-Modell komplett entfernen**
  - Verbleibende `CapsLock`-Referenzen in `docs/DESKTOP_UI.md`, `services/compositor/src/ui.rs` und `adapter-aarch64` (`[GFX]`-Log, ungenutzte `DesktopCommand`-Pfade) vollständig tilgen.
- [ ] **Zweigleisige Input-Pipeline (`handle_app_input` vs. `DesktopControls`) vereinheitlichen**
  - Imperatives `handle_app_input` läuft vor dem deklarativen `DesktopControls`-Decorator-Stack, während `SettingsControls` dahinter hängt.
  - Ziel: Eine einzige, explizite Decorator-Routing-Kette (`Modal` → `Globale Alt-Shortcuts` → `Aktive Region`), und `Settings` regulär als `AppHost`-App behandeln.
- [ ] **`DesktopSession` aus `kernel/adapters/aarch64` in einen hardwareblinden Service-Crate (`services/desktop`) extrahieren**
  - Derzeit leben ~4.500 Zeilen Desktop-Orchestrierung im AArch64-Kernel-Adapter. `x86_64`, `riscv64` und `adapter-linux-sim` können ihn so nicht unverändert teilen, und Desktop-Tests brauchen QEMU statt Millisekunden-Host-Tests.
  - Ziel: Hardwareblinder Crate `services/desktop` (`#![no_std]`, `#![forbid(unsafe_code)]`), der auf AArch64, x86_64 und im Linux-Sim identisch läuft.
- [ ] **Desktop-Apps aus EL1 (`.bss`) in echte isolierte EL0-Prozesse verlagern**
  - `badger-text`, `badger-calc` und `Settings` laufen im Desktop noch im privilegierten EL1-Kernel-Adressraum (`LocalAppHost`). Ein App-Panic reißt den Kernel mit.
  - Ziel: `El0AppHost` über die bereits verifizierten `ChannelCap`s + 4-KiB-`FrozenUiPage`s (ADR-001).
- [ ] **`virtio-gpu` & `virtio-input` in isolierte EL0-Treiberprozesse migrieren (`MmioCap` / `DmaCap` / `IrqCap`)**
  - Analog zu `drivers/pl011` aus dem Kernel-Bring-up herauslösen, inklusive Damage-Region-Clipping für 1920×1080-Scanouts.
- [ ] **Geordneter 2-Phasen-App-Shutdown bei `Log Out` / `Restart` / `Shut Down`**
  - Aktive `InProgress`/`PendingInput`-Tasks im Trusted-Path-Power-Modal anzeigen; Phase 1: kooperatives `LifecycleEvent::SessionClosing` mit hartem Timeout (Flush in `badger-store`); Phase 2: deterministischer Capability-Entzug, Zeroize der Realm-Keys in RAM, Übergang in `RealmGate` / `MachinePower`.
  - Optional separater **Lock**-Zustand (nur Compositor/Input pausiert, Tasks laufen weiter) strikt getrennt von rückstandsfreiem `Log Out`.

### D. Internationalisierung & Versionierungs-UX (`P3`)

- [ ] **Versionen visuell durchblättern & vergleichen (Timeline-Card / Diff-Ansicht)**
  - `PreviousVersion` springt aktuell nicht-destruktiv zur vorherigen Revision. Eine schlanke deklarative Versions-Ansicht (Zeitstempel, `Checkpoint` vs. `AutoSave`, Vorschau, Wiederherstellen) nutzt die bereits persistierte `VersionHistory` in `badger-storage` voll aus.
- [ ] **Encrypted Realm-Storage direkt an den Desktop-`VersionedObjects`-Stack koppeln**
  - Aktuell schreibt der Desktop-Prototyp direkt auf `LogStore` (`NOTE_VERSION_ROOT` / `NOTE_CATALOG_ROOT`). Ziel: Per-User-Realm-Verschlüsselung (`RealmStorage` + `ChaCha20Poly1305` + Crypto-Shredding bei Logout/Delete) als austauschbarer `ObjectStore`-/`VersionedObjects`-Decorator einklinken.
- [ ] **Lokalisierte `IntentManifest`s (`services/loader`)**
  - Mehrere Sprachpakete pro App-Manifest mit deterministischer Fallback-Kette.
- [ ] **Community-CAS-Sprachpakete (`badger-storage`)**
  - Reine Daten-Overlays `TranslationPack { target_app_hash, language, entries }` mit **0 Capabilities** – neue Sprachen für beliebige Apps ohne Neukompilierung.
- [ ] **Sprache & Tastaturlayout pro Task / Dokument**
  - Optionales `Task::language: Option<LanguageTag>` (z. B. linker Split `DE` + DE-QWERTZ, rechter Split `EN` + US-QWERTY mit automatischem Wechsel beim Fokus).

### E. Fundamentale Architektur-, Skalierungs- & Sicherheitslücken (`Grundprobleme`)

- [ ] **EL1-Boot-Stack-Flaschenhals auflösen (256-KiB-Kernel-Stack trägt aktuell das gesamte OS)**
  - Solange Boot-Bring-up, Treiber, `LogStore`, `badger-storage`, Compositor, Intent, Apps und Self-Tests gemeinsam auf dem einen 256-KiB-EL1-Stack laufen, erzeugen Value-Rückgaben großer `no_std`-Typen (`UiTree`, `ContentCatalog`, `VersionRegistry`, `LogStore`) Debug-Stack-Overflows (`__stack_guard_start`) und erzwingen `.bss`-Workarounds sowie `opt-level`-Overrides in `Cargo.toml`.
  - Ziel: Durch Extraktion in `services/desktop` + EL0-Prozesse (eigener Stack & Adressraum pro Service/App) und Ausgabepuffer (`&mut ...`) an heißen Grenzen dauerhaft beseitigen.
- [ ] **Zero-Heap-Grenze sauber zwischen Kernel und Userspace ziehen (Skalierung über Mini-Limits hinaus)**
  - Kernel (`badger-core`, Treiber, `badger-abi`) bleibt 100 % Zero-Heap; in EL0-Apps und Storage-Indizes sprengen feste Compile-Time-Arrays (`TextBuffer::<1024>`, `DEFAULT_MAX_CATALOG_RECORDS = 16`, `VersionRegistry = 16 × 8`, 1-Chunk-`RootCatalog` mit 472 Bytes / ~12 gepinnten Blobs) aber die Alltagstauglichkeit.
  - Ziel: Quota-begrenzte dynamische EL0-Speicher-/Seitenverwaltung für Apps sowie mehrstufige/paginierte Indizes (z. B. B-Tree/HAMT) über `badger-store` für tausende Objekte und lange Dokumente.
- [ ] **„Sicherheits-Inseln“ im echten Boot-Pfad scharf schalten (keine Demo-Umgehungen)**
  - Bestehende getestete Sicherheitsbausteine wirklich aktiv im Live-Desktop verdrahten: `RealmStorage` (AEAD-Verschlüsselung + Crypto-Shredding) statt unverschlüsseltem `LogStore`, `El0AppHost` statt EL1-`LocalAppHost`, echtes Login über `RealmGate` statt Demo-Auto-Login (`mario` / `password`), sowie persistente Benutzerkonten, `UserIntentProfile` und `SettingsState` im verschlüsselten User-Realm.
- [ ] **Echte Hardware-Entropie, CSPRNG & Memory-Hard-KDF einführen**
  - Aktuell nutzen `ProvisionedAuthority` (`0xBADC_0FFE_E000_0000`) und `SlidingAslrBias` (ASLR) konstante/deterministische Seeds ohne Hardware-Entropie; `RealmKey::derive_from_passphrase` nutzt iteriertes SHA-256 statt einer memory-hard KDF.
  - Ziel: Hardware-Entropiequelle (`virtio-rng`, ARM `RNDR`, x86 `RDRAND`/`RDSEED`) + CSPRNG für ASLR, Session-Tokens, AEAD-Nonces und Salze; Upgrade der Passphrase-KDF auf Argon2id (oder scrypt) mit einstellbarem Memory-Budget.
- [ ] **Statische Generik-Türme an Subsystem-Grenzen aufbrechen**
  - Tief geschachtelte generische Typen (`GatedDesktop<..., AuditedNoteArchive<MaxBytesNoteArchive<VersionedNoteArchive<RetainedObjects<DeduplicatedObjects<StoreVersionedObjects<...>>>>>>>`) blähen Compile-Zeiten, Binary-Größe (Monomorphisierung) und Stack-Frames auf und machen Fehlermeldungen schwer lesbar.
  - Ziel: Generische Decorators innerhalb von Crates behalten, aber an Subsystem-Grenzen konsequent über EL0-IPC oder dünne Trait-Objekte (wie `StoreLedger<'a>(&mut dyn ObjectStore)`) entkoppeln.
- [ ] **Echtes Multicore (SMP) statt Single-Core-Bring-up**
  - Core 1–3 werden aktuell geparkt; statische Helfer wie `OnceDmaSlot` (`unsafe impl Sync`) beruhen auf Single-Core-Annahmen.
  - Ziel: Sekundär-Core-Bring-up (PSCI / APIC), IPIs, TLB-Shootdowns, echte Synchronisationsprimitive und mehrkernfähiger Scheduler.
- [ ] **Reale Hardware-Treiber jenseits der QEMU-VirtIO-Blase**
  - Für echte Classic PCs und Raspberry Pi fehlen noch echte Peripherietreiber: USB-HID / xHCI (Tastatur & Maus ohne VirtIO), NVMe/AHCI, reales ACPI-Power-Management und perspektivisch WLAN/Ethernet-NICs.
- [ ] **Vollständiger Netzwerk-Stack (IP / DHCP / DNS / TCP / UDP / TLS 1.3)**
  - `virtio-net` und die 3-Tier-`NetCap`-Policy (`Offline` / `LAN-Only` / `Internet-Only`) arbeiten bislang nur auf Ethernet-Frame-Ebene; für isolierte `WebSearch`, Updates oder Netzwerk-Apps fehlt ein sicherer, isolierter EL0-Netzwerk-Stack inklusive TLS 1.3.
- [ ] **Kryptografische App-Signaturen & A/B-OS-Updates mit Rollback**
  - `badger-loader` prüft aktuell SHA-256-Digests; für echte Software-Installation fehlen asymmetrische Signaturen (z. B. Ed25519) für App-Bundles sowie atomare A/B-System-Updates.
- [ ] **Grafik-, Font- & Audio-Fundament für echten Desktop-Alltag**
  - Aktuell rendert `badger-compositor` per CPU mit einer 5×9-Latin-1-Bitmap-Font und ohne Audio-Subsystem.
  - Ziel: Vollständige Unicode-Vektor-/Anti-Aliasing-Font-Rasterisierung, Widget-basiertes Damage-Clipping für 1080p/4K sowie ein capability-geschütztes Audio-Subsystem (`virtio-sound` / HDA / I2S) angebunden an `badger-privacy::MediaBroker`.

---

## 2. Was ich tun würde, wenn ich komplett freie Hand hätte

Wenn ich die Roadmap ab morgen ohne Kompromisse selbst priorisieren dürfte, würde ich **nicht** zuerst neue Features oder Apps bauen – ich würde in **fünf klaren Schritten** das Fundament so sauber ziehen, dass Badger OS sich ab dort fast wie von selbst weiterentwickelt:

### Schritt 1: `kernel/adapters/aarch64/src/desktop.rs` sofort aufspalten → `services/desktop`
4.500 Zeilen Desktop-Logik in einem AArch64-Kernel-Adapter sind die größte Bremse im gesamten Projekt.
- Ich würde `DesktopSession`, `GatedDesktop`, `HostedApps`, `IntentSurface` und die Selbsttests in einen hardwareblinden `#![no_std]`, `#![forbid(unsafe_code)]` Crate **`services/desktop`** ziehen.
- **Effekt:**
  1. `adapter-aarch64`, `adapter-x86_64` (UEFI GOP) und `adapter-linux-sim` teilen **100 % denselben Desktop** ohne Code-Divergenz.
  2. Alle Desktop-Flows (Auto-Save, Time-Travel, Split-Fokus, Sprachwechsel, Logout) laufen in **< 0,2 Sekunden als native Host-Tests** statt nur über 15-Sekunden-QEMU-Boots.
  3. Gleichzeitig fliegen `NavSelfTest`-Leaks aus der Live-Session, `elapsed_ms += 10` wird durch echte `MonotonicClock` ersetzt, und die zweigleisige Input-Pipeline (`handle_app_input` vs. `DesktopControls`) wird zu **einer** sauberen Decorator-Kette vereint.

### Schritt 2: Das „Datei“-Konzept endgültig beerdigen – *ein* OS-weites Objekt- & Zeitreise-Modell
Mit `badger-storage::version` haben wir bereits den Kern eines Plan-9-/Venti-artigen Systems gebaut. Mit freier Hand würde ich das konsequent zu Ende denken:
- **Kein App-spezifisches Speicher-Silodenken mehr:** Jede App (`Note`, `Calc`, `Settings`, `Spreadsheet`, später `Code` & `Mail`) arbeitet auf **demselben** OS-Dienst `VersionedObjects` + `ContentIndex` – automatisch verschlüsselt im entsperrten `UserRealm` (`ChaCha20Poly1305`) und automatisch über `AutoSaveHost` geschützt.
- **`Settings` selbst wird ein versioniertes Objekt** im User-Realm: Theme, Sprache, Textgröße und Layout überleben Reboots automatisch und lassen sich per Intent Search zurücksetzen.
- **Universelle Zeitreise als OS-Verb:** Nicht nur `PreviousVersion`, sondern ein einziges Compositor-Overlay (*„Verlauf“ / „History“*), das für **jedes** fokussierte Objekt funktioniert – egal aus welcher App es stammt. `Ctrl+Enter` bleibt der bewusste „Meilenstein setzen“-Moment (`Checkpoint`), alles dazwischen passiert unsichtbar und kollisionsfrei im Hintergrund.

### Schritt 3: Echte Isolation aktivieren (`LocalAppHost` → `El0AppHost`)
Das Beeindruckendste an Badger OS ist, dass der Mikrokernel EL0-Prozesse, ASID-Isolation, Zero-Copy-`FrozenUiPage`s und `CapTable`s **bereits besitzt und im Boot testet** – aber der Desktop sie noch gar nicht nutzt.
- Ich würde `LocalAppHost` im Kernel durch `El0AppHost` ersetzen: Jede geöffnete App (`badger-text`, `badger-calc`, `settings`) startet als echter unprivilegierter EL0-Prozess aus ihrem `badger-store`-Bundle.
- Stürzt der Texteditor ab, zeigt der Trusted Compositor eine ruhige Wiederherstellungs-Karte („App wurde neu gestartet – letzte Auto-Save-Version von vor 3 s bereit“) – der Desktop, alle anderen Tasks und der Kernel zucken nicht einmal.
- Danach folgen `virtio-gpu` und `virtio-input` (inkl. Multi-Input für Tastatur + Maus/Tablet) in eigene EL0-Treiberprozesse.

### Schritt 4: Radikale Tastatur- & Fokus-Klarheit (Null historische Altlasten)
- Sämtliche `CapsLock`-Reste aus Code, Logs und Doku restlos entfernen.
- `TextViewportUi` auf ruhiges, sichtbare-Zeilen-basiertes Scrolling umbauen und den Editor mit `DocumentKind::Code` + `CodeLens` + `BracketDiagnostics` + echtem Mehr-KiB-Puffer zu einem Werkzeug machen, in dem man **wirklich** Quellcode und lange Notizen schreiben will (Dogfooding: Badger OS in Badger OS editieren).
- Sprache & Tastaturlayout optional pro Dokument/Task binden, sodass deutsches Schreiben links und englisches Coden rechts ohne manuelles Umschalten funktioniert.

### Schritt 5: Elegante Objekte (Yegor-Prinzipien) als feste Architektur-Leitplanke
- Die aktuelle EO-Refaktorierung hat gezeigt, wie viel klarer der Code wird, wenn es **keine** Two-Phase-Inits (`empty()` + `hydrate()`), **keine** Setter (`set_clock`), **keine** versteckten Hardcoded-Decorators und **keine** 6-stufigen `.inner_mut()`-Ketten mehr gibt.
- Mit freier Hand würde ich diese Disziplin in `xtask` als Architektur-Check absichern: kleine Interfaces (≤ 5 Methoden), kleine Objekte (≤ 5 Felder), reine Komposition ausschließlich an der Composition Root, und null `unsafe` außerhalb der winzigen HAL-Brücken.

---

> **Kurzfassung meiner Priorität:**
> **1. `services/desktop` extrahieren** → **2. Echte `MonotonicClock` + `RealmStorage`-Verschlüsselung + einheitliche Input-Pipeline** → **3. `El0AppHost` (echte App-Isolation)** → **4. Editor-Alltagstauglichkeit (große Dokumente, ruhiges Scrolling, Code-Modus, History-Overlay)** → **5. EL0-GPU/Input + 2-Phasen-Shutdown.**
