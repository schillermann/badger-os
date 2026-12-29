# Leitfaden: Hardware-Bugs mit KI eingrenzen

Destilliert aus dem Surface-Pro-3-Kopfhörer-Fix ([`surface-pro3/HEADPHONE_AUDIO.md`](surface-pro3/HEADPHONE_AUDIO.md)).
Gilt für jedes Problem, das **nur auf echter Hardware** auftritt (Audio, Input, Storage, Display …).

## Rollen

- **KI:** Hypothesen, Test-Branches, Host-Verifikation, Doku. Baut/bootet **nicht** auf der Hardware.
- **Mensch:** baut das Image (`cargo xtask usb-image --release`), testet die feste Szenario-Matrix, meldet ✅/❌.
- Jede Hardware-Runde kostet Minuten → **pro Runde maximal viel Information** herausholen.

## Leitpfad

1. **Referenz sichern, bevor man rät.**
   Funktionierendes System (meist Linux) mitschneiden: Register-/Verb-Trace (`ftrace`), Dumps vorher/nachher,
   ACPI. Ablegen unter `docs/hardware/<gerät>/`. Ohne Referenz → zuerst Sammelskript schreiben.
2. **Zuerst exakt nachspielen, dann reduzieren.**
   „Zustand identisch“ reicht nicht – *Reihenfolge, Wiederholungen und Timing* zählen.
   Wire-exakte Replay der Referenz bauen; erst wenn sie auf Hardware ✅ ist, wird gekürzt.
3. **Mehrere Änderungen? → A/B-Test.** Jede Kandidaten-Änderung einzeln abschalten (`ab/test-a-…`, `ab/test-b-…`).
4. **Kürzen per Bisektion, in Gruppen nach Bedeutung** (z. B. Eingangs-Pins, Mixer, ADC):
   - Runde: Hälfte X aus, Hälfte Y aus.
   - **Gehen beide → Kontrolle „alles aus“ (Z).** Geht Z: alles überflüssig. Geht Z nicht: ODER-Beziehung.
   - Nur die fehlschlagende Seite weiter halbieren.
5. **Aufräumen ist auch ein Experiment.** Deduplizieren, L/R-Writes zusammenfassen, umsortieren *ändert das
   Wire-Verhalten* (SP3: Dedup → Kopfhörer stumm). Daher:
   - Refactor **wire-exakt** zum letzten ✅-Build halten und das im Fake beweisen (Mitschnitt-Diff, s. u.).
   - Vereinfachungen nur als eigene, hardware-getestete Runde.
6. **`main` nur nach Hardware-✅** – per Fast-Forward vom Test-Branch, danach `ab/*` lokal + `origin` löschen.
7. **Jedes Ergebnis sofort dokumentieren** – inklusive Sackgassen (siehe unten).

## Branch- & Test-Hygiene

| Regel | Warum |
|---|---|
| Test-Code nur auf `ab/<runde>-<inhalt>`, gepusht | Mensch baut auf eigener Maschine |
| Deaktivieren = auskommentieren + Marker (`// BISECT:`, `// AB-TEST`) | sichtbar im Diff, leicht rückgängig |
| Test-Branches müssen `cargo xtask verify-host` bestehen | sonst testet man Build-Fehler statt Hardware |
| Mensch nach jedem Test: `git switch main` | Doku-Commits landeten sonst auf Test-Branch |
| KI baut Test-Branches in eigenem `git worktree` (Pfad im Agent-Scratch, außerhalb von `/workspace` ist evtl. nicht beschreibbar) mit **eigenem** `CARGO_TARGET_DIR`, schaltet **nie** den gemeinsamen Checkout um | Mensch und KI teilen sich den Checkout; ein `git switch` des Menschen verschob sonst uncommittete KI-Änderungen |
| Nach dem Push eines Test-Branches im Worktree `git checkout --detach main` ausführen | Git sperrt ausgecheckte Branches über alle Worktrees hinweg – sonst schlägt `git switch ab/…` beim Menschen fehl |
| Kein geteiltes `target/` zwischen Worktree und Checkout | `xtask` backt seinen Workspace-Pfad ein → nach Löschen des Worktrees schlägt `cargo xtask` fehl (Fix: `touch xtask/src/*.rs`) |
| Test-Branch erst committen/pushen, wenn `verify-host` ✅ (`… \| tail` verschluckt Exit-Codes!) | ein roter Branch wurde sonst trotzdem gepusht |
| Feste Szenario-Matrix pro Runde (z. B. Boot ohne/mit Gerät, Hotplug ein/aus) | Ergebnisse vergleichbar |

## Wire-Vergleich im Fake (Beweis „verhaltensgleich“)

Temporär im Fake-`handle_verb` loggen, beide Branches mitschneiden, `diff`.
**Vorher eigene Änderungen committen oder stashen** – das `git checkout` am Ende verwirft *alle* Änderungen der Datei:

```rust
fn handle_verb(&mut self, verb: u32) -> u32 { extern crate std; std::eprintln!("VERB {:08x}", verb); /* … */ }
```
```bash
cargo test -q -p badger-intel-hda <test> -- --nocapture 2>&1 | grep '^VERB' > /tmp/a.txt   # pro Branch
diff /tmp/a.txt /tmp/b.txt && echo IDENTICAL
git checkout -- drivers/intel-hda/src/lib.rs                                              # Log wieder raus
```

## Dokumentation

- **Handoff** (`<GERÄT>_<THEMA>_NEXT_STEPS.md` im Root, *nicht* committen): Stand, nächste Runde, Ergebnis-Matrix.
- **Dauerhaft** (`docs/hardware/<gerät>/<THEMA>.md`): Ergebnis, Tabelle *Branch · deaktiviert · Ergebnis*,
  Sackgassen, Erkenntnisse. Commit-Messages nennen den Hardware-Befund.

## Bekannte Fallen

- **Status-Bits können read-only/unzuverlässig sein** (SP3 `COEF 0x67`) – nicht als Erfolgsindikator nutzen.
- **Delays nicht per Iterations-Cap kürzen** – Hardware-Waits brauchen echte Deadline-Zeit (`delay_ns`).
- **Read-Modify-Write nur bei gültigem Read-back** – sonst wird ein Register mit `0x0000` überschrieben.
- **Gefährliche Diagnose isolieren** – z. B. gepuffertes Lesen von `/dev/port` friert Linux ein; nur hinter Opt-in.
- **Vendor-spezifische Sequenzen eng gaten** (`vendor_id`), damit andere Geräte den generischen Pfad behalten.
