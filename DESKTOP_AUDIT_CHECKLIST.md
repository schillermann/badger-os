# Badger OS Desktop & Input Audit — Checkliste

Systematische Tiefenprüfung des grafischen Desktop-Pfads (**VirtIO-Input → Event-Loop → Fokus-State-Machine → `DesktopControls` → `Workspace` → `LocalAppHost` → `badger-text` / `badger-calc`**).

---

## P0 — Kritische Fokus-, Input- & State-Machine-Bugs

- [x] **Split-Brain-Fokusmodell in ein geschlossenes `DesktopFocus`-Enum zusammenführen**
  - **Fundstelle:** `kernel/adapters/aarch64/src/desktop.rs` (`DesktopFocus`, `PowerModalSession`, `ReturnFocus`, `NavCursor`, `DesktopSession`)
  - **Problem:** Der Fokus ist auf 5 unabhängige Variablen verteilt. Unmögliche Zustände sind repräsentierbar (z. B. `NavFocus::Typing` + `SearchVisibility::Open`, `NavFocus::NavStatus` + `RailSession::SplitPicker`). Jeder Decorator (`SettingsControls`, `SplitFocusControls`, `SearchOpenHints`, `PowerModalControls`) muss per Boolean-Guard raten, wo der Fokus liegt, und jeder `execute()`-Arm muss manuell 3–4 andere Zustände zurücksetzen.
  - **Ziel:** Ein einziges geschlossenes Enum (`DesktopFocus::App | Search | StatusPill(StatusPillAction) | TaskRail(RailSession) | PowerModal(PowerModalSession)`), sodass der Compiler ungültige Kombinationen verhindert. *(Umgesetzt: `PowerModal` & `IntentBar::visibility` eliminiert, `DesktopSession` auf 3 Attribute und `NavCursor` auf 3 orthogonale Attribute geschrumpft.)*

- [x] **`NavFocus::NavApp` vs. `NavFocus::Typing` bereinigen (blockiert Tippen nach Rail-Auswahl)**
  - **Fundstelle:** `kernel/adapters/aarch64/src/desktop.rs` (`focus_task_at`, `open_settings_app`, `handle_app_input`) und `services/compositor/src/scene/controls.rs` (`GlobalNavControls`)
  - **Problem:** `CapsLockToggle` ist ein No-Op, aber `focus_task_at` (bei `Enter` in der Task-Rail) und `open_settings_app` setzen noch `NavFocus::NavApp`. `handle_app_input` liefert Tasteneingaben jedoch nur bei `NavFocus::Typing` an Apps — stattdessen fängt `GlobalNavControls` Einzelbuchstaben (`f`, `t`, `r`, `e`, `q`, `Space`) ab. Im Split wechselt `Alt+A` aus `NavApp` heraus zudem direkt in die andere Hälfte, statt Tippen zu ermöglichen.
  - **Ziel:** Konsequent modeless: App-Fokus ist immer `Typing` (`DesktopFocus::App`). *(Umgesetzt in `DesktopSession`; `NavFocus::NavApp` wird nicht mehr betreten.)*

- [x] **`Esc`-Kollision im Fullscreen auflösen (blockiert `WRITE ↔ NAVI` im Text-Editor)**
  - **Fundstelle:** `kernel/adapters/aarch64/src/desktop.rs` (`handle_app_input`, `InputEvent::Escape`)
  - **Problem:** Im Fullscreen wird `Escape` vor `apps.deliver(...)` abgefangen, um Fullscreen zu verlassen. Dadurch kann man in `badger-text` im Fullscreen nicht mehr per `Esc` zwischen `WRITE` und `NAVI` wechseln.
  - **Ziel:** Klare Modalitätsgrenze — `Alt+...` gehört exklusiv dem Desktop (Fullscreen rein/raus über `Alt+F`), `Esc` gehört immer der aktuell fokussierten Region (bei App-Fokus immer zuerst an die App; nicht-modale Apps fallen weiterhin auf `Dismiss` durch). *(Umgesetzt.)*

- [x] **`Space`-Durchfall aus Apps in `SearchControls` verhindern**
  - **Fundstelle:** `kernel/adapters/aarch64/src/desktop.rs` (`LocalAppHost::deliver`) & `services/compositor/src/scene/controls.rs` (`SearchControls`)
  - **Problem:** Konsumiert eine App `Space` nicht (`badger-text` im `NAVI`-Modus oder `badger-calc`), liefert `deliver()` `false` und `SearchControls` fängt `(Closed, Typing, ' ') => OpenSearch` ab. Ein versehentlicher Druck auf die Leertaste reißt den Nutzer aus der App in die Intent Search (obwohl Search auf `Alt+Space` liegt).
  - **Ziel:** Bare `Space` bei App-Fokus nicht mehr als `OpenSearch` interpretieren (nur `Alt+Space` / `Ctrl+K`). *(Umgesetzt & in `badger-compositor` getestet.)*

- [x] **Rail-Preview im Split ohne Zerstörung der anderen Split-Hälfte reparieren**
  - **Fundstelle:** `kernel/adapters/aarch64/src/desktop.rs` (`RailPreviewOrigin`, `step_task_rail`, `cancel_task_rail_preview`, `focus_task_at`)
  - **Problem:** Im Split `(Links = A, Rechts = B)` überschreibt bloßes Durchblättern in der Rail (`Alt+R` → `S` → `S` → `W`) dauerhaft den linken Slot mit `C`, ohne dass `Enter` gedrückt wurde.
  - **Ziel:** `RailPreviewOrigin` sichert das vollständige `WorkspaceLayout` und wendet `preview()` / `restore()` so an, dass der Partner-Slot beim Durchblättern immer erhalten bleibt. *(Umgesetzt & im QEMU-`NavSelfTest` verifiziert.)*

- [x] **`Q` / `Alt+Q` während aktivem `SplitPicker` / `RailPreview` absichern**
  - **Fundstelle:** `kernel/adapters/aarch64/src/desktop.rs` (`close_task_at`, `close_focused_task`)
  - **Problem:** `close_task_at` prüft beim Schließen nur `rail_preview_task_id()`, nicht `split_picker_anchor()`. Wird der gepinnte Anchor-Task geschlossen, hält `SplitPickerState` eine tote `TaskId`. `close_focused_task` (`Alt+Q`) räumt `rail_session` gar nicht auf.
  - **Ziel:** Beim Schließen des Anchor-Tasks oder fokussierten Tasks `RailSession` sauber abbrechen/zurücksetzen. *(Umgesetzt in `close_task_at` & `close_focused_task`.)*

- [x] **Key-Repeat für Eingabe- & Navigationstasten wieder ermöglichen**
  - **Fundstelle:** `drivers/virtio-input/src/lib.rs` (`NoToggleRepeatRawSource`) & `kernel/adapters/aarch64/src/desktop.rs` (`QemuDesktop::activate`)
  - **Problem:** `NoRepeatRawSource` verwirft pauschal **alle** `KEY_REPEAT`-Events. Gedrückthalten von `Backspace`, Pfeiltasten oder `WASD` im Text-Editor funktioniert nicht.
  - **Ziel:** `NoToggleRepeatRawSource`-Decorator unterdrückt `KEY_REPEAT` nur für Toggle-Tasten (`CapsLock`, `Esc`), Modifier und `Alt+...`-Shortcuts, während Editier-/Navigationstasten sauber wiederholen. *(Umgesetzt & in `badger-virtio-input` getestet.)*

---

## P1 — Wichtige UX-, App- & Split-Lücken

- [x] **App-übergreifendes Clipboard für Split-Workflows einführen**
  - **Fundstelle:** `apps/text/src/session.rs` (`clipboard`, `sync_clipboard`) & `kernel/adapters/aarch64/src/desktop.rs` (`LocalAppHost::broadcast_clipboard`)
  - **Problem:** Das Clipboard steckt isoliert in jeder einzelnen `EditorSession`. Kopieren (`c`) in der linken Split-Note und Einfügen (`v`) in der rechten Split-Note funktioniert nicht.
  - **Ziel:** Gemeinsames Clipboard im `LocalAppHost`, beim Spawn & nach Copy/Cut auf alle offenen Text-Editoren synchronisiert und bei Logout rückstandsfrei geleert. *(Umgesetzt.)*

- [x] **Mausklick im Split soll Fokus umschalten (und Editor-Cursor setzen)**
  - **Fundstelle:** `kernel/adapters/aarch64/src/desktop.rs` (`handle_app_input`, `InputEvent::PointerClick`)
  - **Problem:** Ein Klick auf eine `UiNode::Action` in der zweiten Split-App führt zwar die Aktion aus, schaltet aber den aktiven `SplitSlot` nicht um — Tastatureingaben gehen weiter an die alte Hälfte. Klicks auf den Karten-Body/Header außerhalb von Buttons tun gar nichts.
  - **Ziel:** Jeder Klick in eine Split-Karte (`PrimaryCard`/`SplitRightCard`) fokussiert zuerst deren `SplitSlot` und setzt `DesktopFocus::App`. *(Umgesetzt; Cursor-Positionierung innerhalb von `EditableLine` bleibt als separates Editor-Feature.)*

- [x] **`ResizeControls` (`Ctrl+W/A/S/D`) auf App-Fokus beschränken**
  - **Fundstelle:** `services/compositor/src/scene/controls.rs` (`ResizeControls`, `StandardControlsChain`)
  - **Problem:** `ResizeControls` sitzt ganz außen vor `SearchControls`, `TaskRailControls` und `StatusPillControls`. Dadurch skaliert `Ctrl+W/A/S/D` die App im Hintergrund selbst bei geöffneter Intent Search / Task-Rail.
  - **Ziel:** Resize nur bei aktivem App-Fokus (`Typing` / `NavApp`) und geschlossener Intent Search zulassen. *(Umgesetzt & in `badger-compositor` getestet.)*

- [x] **Kapazitäts-Mismatch `MAX_WORKSPACE_TASKS (16)` vs. `LocalAppHost (8)` beheben**
  - **Fundstelle:** `services/workspace/src/lib.rs` (`MAX_WORKSPACE_TASKS = 16`) & `kernel/adapters/aarch64/src/desktop.rs` (`LocalAppHost<MAX_WORKSPACE_TASKS>`)
  - **Problem:** Ab Task #9 legt `Workspace` einen neuen Task an, aber `LocalAppHost::spawn` scheitert lautlos — es entsteht eine leere Karte ohne UI und ohne Input.
  - **Ziel:** `LocalAppHost` direkt auf `MAX_WORKSPACE_TASKS` ausgerichtet, sodass Kapazitäten nie mehr auseinanderdriften. *(Umgesetzt.)*

- [ ] **`badger-text` im Desktop: Pufferlimit, Persistenz & Code-Modus anbinden**
  - **Fundstelle:** `kernel/adapters/aarch64/src/desktop.rs` (`LocalAppHost::spawn`)
  - **Problem:** Im Desktop läuft `badger-text` fest mit `TextBuffer::<1024>` (1 KiB Limit), `NullDiagnostics`, `DocumentKind::Prose` und ohne `DocumentStore` — alle Änderungen gehen beim Schließen/Reboot verloren.
  - **Ziel:** `VaultNoteStore`/`PortalFileStore` anbinden, sinnvolles Dokumentlimit (oder dynamisch/gestreamt) vorsehen und `DocumentKind::Code` + Live-Diagnostics unterstützen.

- [ ] **`TextViewportUi`-Scrolling & Semantic-Zoom-Fenster korrigieren**
  - **Fundstelle:** `apps/text/src/ui.rs` (`TextViewportUi::ui_tree`)
  - **Problem:** `start_line = cursor_line.saturating_sub(max_lines / 2)` rechnet in rohen Zeilennummern statt in sichtbaren Zeilen. Im Semantic Zoom (`Blocks`/`Outline`) kann der Cursor dadurch aus dem sichtbaren Fenster fallen; im Detail-Modus springt der Viewport ab der Bildschirmmitte bei jeder Zeile.
  - **Ziel:** Persistenter Scroll-Offset (ruhiges Scrolling erst am Rand) und Berechnung über sichtbare Zeilen.

- [ ] **Fehlende Basistasten & DE-QWERTZ-Keymap ergänzen**
  - **Fundstelle:** `drivers/virtio-input/src/lib.rs` (`UsQwertyKeymap`, `EvdevInputSource`), `services/compositor/src/app.rs` (`AppInput`), `kernel/adapters/aarch64/src/desktop.rs` (`handle_app_input`)
  - **Problem:** `Delete` (Entf), `Home`, `End`, `PageUp`, `PageDown` fehlen komplett; `Tab` wird nicht an Apps weitergereicht; es existiert nur `UsQwertyKeymap` (kein DE-QWERTZ / AltGr / `äöüß`), obwohl `BitmapFont` und `badger-intent` bereits Deutsch unterstützen.
  - **Ziel:** Fehlende Navigationstasten in `InputEvent`/`AppInput`/`TextKey` durchreichen und eine `DeQwertzKeymap` als `Keymap`-Implementierung ergänzen.

---

## P2 — Hardware-, Laufzeit- & Test-Hygiene

- [ ] **`NavSelfTest` von der produktiven Live-Session isolieren**
  - **Fundstelle:** `kernel/adapters/aarch64/src/desktop.rs` (`QemuDesktop::activate`)
  - **Problem:** `NavSelfTest` mutiert direkt die Live-`session` von `ActiveDesktop` (im Gegensatz zu `PowerSelfTest`, das eine eigene Test-Instanz nutzt). Nach dem Boot startet der Nutzer in den Überresten des Selbsttests (Split + offene Rail).
  - **Ziel:** `NavSelfTest` auf einer separaten Test-Session (`VERIFY_APP_HOST`) ausführen und die Live-Session frisch initialisieren.

- [ ] **Mehrere `virtio-input`-Geräte gleichzeitig unterstützen (Tastatur + Maus/Tablet)**
  - **Fundstelle:** `kernel/adapters/aarch64/src/desktop.rs` (`QemuDesktop::activate`)
  - **Problem:** `bus.find_slot(VirtioDeviceKind::Input)` bindet nur das erste Input-Gerät. Werden Tastatur und Tablet/Maus als separate VirtIO-Geräte angehängt, wird das zweite ignoriert.
  - **Ziel:** Alle `VirtioDeviceKind::Input`-Slots auf dem FDT-Bus enumerieren und über einen kombinierten `InputSource`-Decorator pollen.

- [ ] **Echte `MonotonicClock` statt synthetischem `elapsed_ms += 10` nutzen**
  - **Fundstelle:** `kernel/adapters/aarch64/src/desktop.rs` (`ActiveDesktop::poll_and_present`)
  - **Problem:** `self.elapsed_ms = self.elapsed_ms.saturating_add(10)` hängt an der Loop-Frequenz statt an echter Zeit — Timeouts (z. B. Rail-Peek) laufen nicht deterministisch.
  - **Ziel:** Die bereits initialisierte ARM-Generic-Timer-`MonotonicClock` in `ActiveDesktop` injizieren.

- [ ] **Hardcodierte Telemetrie & Demo-Auto-Login ersetzen**
  - **Fundstelle:** `kernel/adapters/aarch64/src/desktop.rs` (`render_into_with_apps`, `QemuDesktop::activate`)
  - **Problem:** Uhrzeit (`"10:00"`), Datum (`"WED 09 DEC"`), Wi-Fi und Akku sind hardcodiert; der Boot loggt automatisch mit `mario` / `b"password"` ein.
  - **Ziel:** Telemetrie aus echten System-Providern (RTC/Clock, Power/Net-Status) speisen und Boot-Gate im regulären Profil aktiv lassen.

- [x] **Pre-existing `rustfmt`-Fehler in `apps/text/src/lib.rs` beheben**
  - **Fundstelle:** `apps/text/src/lib.rs:496`
  - **Problem:** `cargo xtask test` bricht aktuell im ersten Schritt (`cargo fmt --check`) ab.
  - **Ziel:** `cargo fmt` ausführen und CI-/xtask-Suite wieder vollständig grün halten. *(Umgesetzt.)*

---

## P3 — Tiefere Architektur- & Sicherheits-Schulden

- [ ] **Toten Legacy-Code aus dem alten `CapsLock`/`Alt+A/D`-Modell entfernen**
  - **Fundstelle:** `services/compositor/src/scene/controls.rs` (`DesktopCommand::StepRegion`, `GlobalNavControls` single-key), `kernel/adapters/aarch64/src/desktop.rs` (`step_horizontal`, `ToggleNavMode`)
  - **Problem:** Toter Code suggeriert ein nicht mehr existierendes Navigationsmodell und erschwert Wartung sowie sichere Erweiterungen.
  - **Ziel:** Ungenutzte Commands, Handler und Nav-Ringe konsequent abbauen.

- [ ] **Zweigleisige Input-Pipeline (`handle_app_input` vs. `DesktopControls`) vereinheitlichen**
  - **Fundstelle:** `kernel/adapters/aarch64/src/desktop.rs` (`DesktopSession::apply`, `handle_app_input`) & `services/compositor/src/scene/controls.rs` (`SettingsControls`)
  - **Problem:** Imperatives `handle_app_input` läuft *vor* dem deklarativen `DesktopControls`-Stack; `Settings` sitzt als Sonderfall (`SettingsControls`) *dahinter*. Das führt zu subtilen Prioritätsbugs (`Esc`, `Space`, `Settings`).
  - **Ziel:** Einheitliche, explizite Routing-Reihenfolge: `Modal (Power)` → `Globale Alt-Desktop-Shortcuts` → `Aktive Desktop-Region (Search / Rail / Status / App)` — und `Settings` regulär als `AppHost`-App behandeln.

- [ ] **`DesktopSession` aus `kernel/adapters/aarch64` in einen hardwareblinden Service-Crate extrahieren**
  - **Fundstelle:** `kernel/adapters/aarch64/src/desktop.rs` (~3.000 Zeilen), `kernel/adapters/x86_64`, `apps/desktop-shell`
  - **Problem:** Die gesamte produktive Desktop-Logik lebt im AArch64-Kernel-Adapter. `x86_64` und `desktop-shell` divergieren, und `DesktopSession` lässt sich nur über QEMU-Boot-Tests statt schneller nativer Host-Unit-Tests prüfen.
  - **Ziel:** Hardwareblinden Crate (z. B. `services/desktop`) extrahieren, der auf AArch64, x86_64 und im Host-Simulator identisch läuft.

- [ ] **Desktop-Apps aus EL1 (`.bss`) in echte isolierte EL0-Prozesse verlagern**
  - **Fundstelle:** `kernel/adapters/aarch64/src/desktop.rs` (`LocalAppHost`, `LIVE_APP_HOST`)
  - **Problem:** Obwohl der Kernel bereits EL0-Scheduling, ASID-Isolation und Zero-Copy-IPC verifiziert, laufen `badger-text`, `badger-calc` und `Settings` im Desktop noch im privilegierten EL1-Kernel-Adressraum. Ein App-Panic reißt den gesamten Kernel mit.
  - **Ziel:** `AppHost`-Implementierung über den bestehenden EL0-IPC-/Frozen-Page-Mechanismus (`ADR-001`) statt `LocalAppHost` im Kernel.
