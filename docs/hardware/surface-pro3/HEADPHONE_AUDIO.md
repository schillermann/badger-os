# Surface Pro 3 – 3.5 mm Kopfhörer-Audio: Stand & nächste Schritte

**Stand:** 2026-12-29, ~09:50 Uhr  
**Fix-Commit:** `357f3e2` (`fix(hda): Surface Pro 3 ALC288 headphone output via exact Linux verb replay + GCTL.UNSOL`)  
**Hardware:** Microsoft Surface Pro 3 (`i7-4650U`), HDA `00:1b.0` (`8086:9c20`), Codec Realtek **ALC288** (`10ec0288`)

> **Bit-Referenz (Verbs, Payload-Bits, Widget-Map):** [`HDA_REFERENCE.md`](HDA_REFERENCE.md)
>
> Ersetzt die früheren Root-Handoffs `SURFACE_PRO3_{AUDIO,HEADPHONE,HEADPHONE_CLAUDE}_HANDOFF.md` (gelöscht).
> Linux-Referenzdaten liegen neben dieser Datei: `hda-trace/`, `headphone-dump/`, `acpi-gpio.tar.gz`,
> Sammelskript `collect-acpi-gpio.sh`.

---

## 1. Ergebnis ✅

Auf der echten Hardware bestätigt (Build mit Diagnose-Code, vor dem Aufräumen):

| Szenario | Ergebnis |
|---|---|
| Boot **ohne** Kopfhörer → Lautsprecher | ✅ |
| Boot **mit** Kopfhörer → Kopfhörer | ✅ |
| Kopfhörer während Badger Maze **abziehen** → Lautsprecher | ✅ |
| Kopfhörer während Badger Maze **einstecken** → Kopfhörer | ✅ |

---

## 2. Was den Durchbruch gebracht hat

> **Kurzfassung:**
> 1. Badger spielt beim ALC288 die Linux-Befehlsfolge nach (Strom + Pin-Parken → Sense → HP-Rampe → Pin/EAPD-Restore).
>    Die Eingangs-Pins, der Eingangswähler `0x22`, der ADC `0x09` und die Mischer sind laut Bisektion **nicht** nötig (Abschnitt 8).
> 2. Der Audio-Controller nimmt jetzt Meldungen an, die der Chip von sich aus schickt (`GCTL.UNSOL`).
>
> **A/B-Test (2026-12-29): Die Linux-Befehlsfolge (1) ist die Lösung.** Nur mit der Befehlsfolge
> funktioniert der Kopfhörer; nur `GCTL.UNSOL` allein reicht nicht. `GCTL.UNSOL` bleibt trotzdem drin
> (Linux-Parität, harmlos). Details in Abschnitt 7.

Details:

1. **Replay der Linux-Verb-Sequenz** für ALC288 in `AudioRouter::init`
   ([`replay_linux_alc288`](../../../drivers/intel-hda/src/driver.rs), benannte Verbs, Konstanten `ALC288_D0_WIDGETS` / `ALC288_PARKED_PINS`),
   aus [`hda-trace/02-plug-in-headphones.txt`](hda-trace/02-plug-in-headphones.txt) @ `134.083654`:
   - Phase 1: AFG + alle 16 Widgets `D0`, Pins `0x12/0x13/0x14/0x17/0x19/0x1a/0x21` → `PIN_WIDGET_CTRL = 0x00` → `32 ms` → `GET_PIN_SENSE`
   - HP-Rampe: `0x40` → `80 ms` → **HP Amp-Out R (`0x9000`) + L (`0xA000`) `0 dB`** ← *entscheidend* (Pin `0x21` ignoriert kombiniertes `0xB000`) → `80 ms` → `0xC0`
   - Phase 3: HP Conn-Sel `0`, Lautsprecher `0x14` Pin-Ctl `0x40` / Conn-Sel `1` / Amp-Out mute,
     HP Unsol `0x81`, EAPD `0x14`/`0x17`
   - DAC-Stream/Format/Gain-Verbs (`0x02`/`0x03`) bewusst **weggelassen** (Badger setzt Stream-Tag 1 @ 0 dB selbst)
   - Danach: wenn nicht eingesteckt → Lautsprecher `0x14` wieder unmuten
2. **`GCTL.UNSOL` (Bit 8)** wird beim Controller-Reset gesetzt (wie Linux `azx_init_chip`), [regs.rs `GCTL_UNSOL`](../../../drivers/intel-hda/src/regs.rs).

## 3. Weitere Änderungen dieser Session (bleiben drin)

- **`delay_ns()`** ohne `MAX_POLL_ITERS`-Cap (reines Deadline-Spin mit `spin_loop()`), vorher konnten 35/80-ms-Waits abgeschnitten werden.
- ~~AFG `D3 → D0` Power-Cycle~~ → ersetzt durch [`wake_afg`](../../../drivers/intel-hda/src/driver.rs) (Boot-Power lesen, direkt `D0`, 20 ms settle). D3-Zyklus war laut Hardware-Test `ab/no-afg-cycle` (2026-12-29) unnötig, spart ~120 ms. Firmware übergibt AFG mit `0x400` (`PS-SettingsReset`).
- **`power_all_widgets()`** in `codec.rs`: alle Widgets mit Power-Control (`wcaps` Bit 10) auf `D0`.
- **`update_realtek_coef()`** schreibt nicht mehr, wenn das Read-back ausfällt (verhindert `COEF 0x10 = 0x0000`).
- `HdaCodec::audio_function_group()` (öffentlich), `IntelHdaDriver::afg_boot_power()` (Firmware-Power-Word vor dem Cycle).
- `VERB4_GET_CONVERTER_FORMAT` in `regs.rs`.
- Fake-ALC288 im Test modelliert AFG-Power-State; Test prüft genau einen D3-Zyklus.

### Wieder entfernt (Sackgassen)
- HP-Pin über Lautsprecher-Pfad (`Mixer 0x0d → DAC 0x03`) routen → brachte nichts.
- `COEF 0x67` Bit 0 löschen → **Bit ist read-only** (Status), Schreiben wirkungslos.
- Temporäre Diagnosen (128-COEF-Diff-Tabelle, `cd:`, `c67=`, lange Zusatzzeile) aus `hda_hw.rs` entfernt; nur die normale `Audio: HDA …`-Zeile bleibt (Puffer wieder 200 Byte).

## 4. Offene Punkte

1. ~~Aufgeräumten Build auf Hardware gegenprüfen~~ ✅ `main` @ `430f68f` (Replay + UNSOL), alle 4 Szenarien (2026-12-29).
   Benannte-Verbs-Build `0d7cda0` ebenfalls ✅ auf Hardware (2026-12-29).
2. ~~Committen~~ ✅ `357f3e2` (Quellcode); Referenzdaten nach `docs/hardware/surface-pro3/` archiviert, alte Root-Handoffs/Dumps gelöscht.
3. ~~Ursache eingrenzen~~ ✅ A/B-Test: **Replay** ist die Lösung (Abschnitt 7).
   ~~Replay eingrenzen~~ ✅ G1–G5 überflüssig, Roh-Tabellen durch benannte Verbs ersetzt (Abschnitt 8).
4. **Optional – Live-Hotplug-Pfad:** `poll_jack()` nutzt beim Einstecken noch die kurze 3-Schritt-Rampe (nicht die volle Replay). Funktioniert laut Test, ggf. später vereinheitlichen.
5. **Optional – Generalität:** Replay ist strikt auf `vendor_id == 0x10EC_0288` begrenzt; andere Codecs nutzen weiter den generischen Pfad. Die Replay-Tabellen sind Surface-Pro-3-spezifisch (Pin-NIDs) – falls weitere ALC288-Geräte auftauchen, prüfen.

## 5. Wichtige Erkenntnisse (für spätere Debug-Sessions)

- **Codec-State war längst identisch zu Linux** (Pin `0x21 = c0/00/s1/00`, DAC `0x02 = 10/7f/0011`, `COEF 0x10 = 1822`, 127/128 COEFs gleich) – trotzdem stumm. Erst die Linux-Sequenz half – **nicht** wegen Input-/ADC-/Selector-/Mixer-Widgets (Bisektion, Abschnitt 8), sondern wegen Phase 1 / Rampe / Pin-Restore.
- **`COEF 0x67` Bit 0** ist read-only. Unter Linux `1` = ausgesteckt, `0` = eingesteckt; unter Badger blieb es auch im funktionierenden Build `1111` → **kein verlässlicher Indikator**.
- **ACPI hilft nicht:** `\_SB.PCI0.HDEF._PS0/_PS3` sind leer, Power-Resource `PAUD` ist ein No-Op. Kein externer GPIO/Amp.
- **Niemals `/dev/port` gepuffert lesen** – das hat das Surface unter Linux komplett eingefroren (Python-`read()` liest KiB-weise fremde I/O-Ports vorab). Das Skript (`collect-acpi-gpio.sh`) nutzt jetzt standardmäßig nur debugfs/pinctrl.
- Linux-Referenzdaten (in diesem Ordner): `hda-trace/` (ftrace aller Verbs), `headphone-dump/` (Codec + 128 COEFs, Speaker vs. HP), `acpi-gpio.tar.gz` (DSDT/SSDTs, Pinctrl, COEF 0x67 je Zustand).

## 6. Verifikation

```bash
cargo fmt && cargo xtask verify-host                    # ✅ zuletzt grün
cargo clippy -p adapter-x86_64 --lib --no-default-features --features profile-desktop -- -D warnings  # ✅ (hda_hw.rs)
cargo xtask usb-image --release                         # auf Host mit x86_64-unknown-none
```

---

## 7. A/B-Test: Welche der beiden Lösungen hat geholfen?

> [!IMPORTANT]
> **Ergebnis (2026-12-29, Hardware):** Test A (nur Replay) ✅, Test B (nur `GCTL.UNSOL`) ❌
> → **Die Linux-Befehlsfolge ist die Lösung.** `GCTL_UNSOL` bleibt (Linux-Parität, harmlos).
> Die Test-Branches `ab/test-a-replay-only` / `ab/test-b-unsol-only` wurden danach gelöscht.

**Basis:** Commit `357f3e2` (beide Lösungen aktiv), damit jeder Test nur eine kleine, mit
`git checkout -- <datei>` rückgängig zu machende Änderung ist.

Beide Test-Builds sind **nur für die Hardware** gedacht (nicht committen). Jeweils:
```bash
cargo xtask usb-image --release
```
Dann auf dem Surface testen. Am wichtigsten sind **Boot mit eingestecktem Kopfhörer** und
**Kopfhörer während Badger Maze einstecken**; Abziehen → Lautsprecher kurz mitprüfen.

### Test A – nur Linux-Replay (`GCTL.UNSOL` aus)
In `drivers/intel-hda/src/driver.rs` (in `IntelHdaDriver::probe_and_init`):
```rust
// vorher
mmio.write(REG_GCTL, MmioWidth::U32, GCTL_CRST | GCTL_UNSOL)?;
// Test A (UNSOL wieder ausmaskiert – so bleibt der Import benutzt, keine Warnung)
mmio.write(REG_GCTL, MmioWidth::U32, (GCTL_CRST | GCTL_UNSOL) & !GCTL_UNSOL)?;
```
Zurück: `git checkout -- drivers/intel-hda/src/driver.rs`

### Test B – nur `GCTL.UNSOL` (Linux-Replay aus → generischer Pfad)
In `drivers/intel-hda/src/driver.rs` (in `AudioRouter::init`):
```rust
// vorher
let is_alc288 = output.vendor_id() == 0x10EC_0288;
// Test B
let is_alc288 = false;
```
Damit läuft der alte generische Pfad (`0x00` → 35 ms → Sense → `0x40` → `0xB000` → `0xC0`) statt der Replay.
Zurück: `git checkout -- drivers/intel-hda/src/driver.rs`

### Auswertung & Aufräumen je Ergebnis

| Test A (nur Replay) | Test B (nur UNSOL) | Bedeutung | Aufräumen |
|---|---|---|---|
| ✅ | ❌ | **Replay** ist die Lösung | `GCTL_UNSOL` darf bleiben (Linux-Parität, harmlos). Optional Replay eingrenzen (siehe unten) und die Roh-Tabellen durch benannte Verbs in `codec.rs` ersetzen. |
| ❌ | ✅ | **`GCTL.UNSOL`** ist die Lösung | Replay entfernen (siehe „Replay entfernen“). |
| ✅ | ✅ | Jede allein reicht | Kleinste Lösung behalten: **UNSOL behalten, Replay entfernen**. |
| ❌ | ❌ | Nur die **Kombination** hilft | Beides behalten, nichts entfernen. |

**Replay entfernen** (nur wenn Test B ✅):
1. In `driver.rs` löschen: `ALC288_LINUX_PHASE1`, `ALC288_LINUX_PHASE3`, `LINUX_SENSE_SETTLE_NS`,
   `fn replay_linux_alc288`, `fn send_raw_verbs`.
2. In `AudioRouter::init` den Zweig `if spk_pin != hp_pin && is_alc288 { … }` samt `let is_alc288` löschen;
   aus `} else if spk_pin != hp_pin {` wird wieder `if spk_pin != hp_pin {`.
3. Achtung: der generische Pfad setzt `SET_CONNECT_SEL` für `Pin 0x21` nicht mehr selbst (wurde mit der
   Replay entfernt) – die Pfadwahl kommt aus `HdaCodec::enable_pin` (Jack-first → `0x0c`/DAC `0x02`).
   Test `surface_pro3_realtek_alc288_configures_speaker_and_headphone_over_corb_rirb` erwartet
   `pin21_sel == 0` – sollte unverändert grün sein.
4. `cargo fmt && cargo xtask verify-host`, danach **nochmal alle 4 Szenarien auf Hardware**.

**Replay eingrenzen** (optional, nur wenn Test A ✅ und B ❌): In `ALC288_LINUX_PHASE3` gruppenweise Einträge
auskommentieren und jeweils testen, um das entscheidende Widget zu finden:
- Input-Pins: `0x0127_0720` (`0x12`), `0x01D7_0720`/`0x01E7_0740` (in Phase 1), `0x0187_0724`/`0x0187_0882` (`0x18`)
- Eingangswähler: `0x0227_0105` (`0x22 = 5`)
- Aufnahme-Wandler/ADC: `0x0093_5080`, `0x0093_6080` (`0x09`), `0x0123_5000`/`0x0123_6000` (`0x12` In-Amp)
- Loopback-Mixer `0x0b`: `0x00B3_5x80` / `0x00B3_6x80`, Beep `0x00B3_5400`/`0x00B3_6400`
- Mixer `0x0c`/`0x0d`: `0x00C3_…`, `0x00D3_…`
Danach den gefundenen Verb-Satz benannt in `HdaCodec::apply_vendor_coefs` (ALC288-Zweig) übernehmen und
die Roh-Tabellen löschen.

### Weitere Kandidaten (optional, nicht nötig)
Diese Änderungen waren schon **vor** dem Durchbruch aktiv und haben allein nicht geholfen; ob sie
zusätzlich nötig sind, ist ungeklärt:
- ~~AFG `D3 → D0` Power-Cycle~~ ✅ unnötig (Hardware 2026-12-29), ersetzt durch `wake_afg` (direkt `D0`).
- `power_all_widgets()` in `codec.rs` – Replay Phase 1 macht dasselbe für ALC288.
- `delay_ns()`-Fix und `update_realtek_coef()`-Härtung sind **echte Bugfixes** → immer behalten.

### Aufräumen ✅ (erledigt 2026-12-29)
- Referenzdaten archiviert in `docs/hardware/surface-pro3/`: `hda-trace/`, `headphone-dump/`, `acpi-gpio.tar.gz`,
  `collect-acpi-gpio.sh` (Hinweis: raw `/dev/port` nur mit `SP3_RAW_GPIO=1`).
- Gelöscht: `SURFACE_PRO3_{AUDIO,HEADPHONE,HEADPHONE_CLAUDE}_HANDOFF.md`, `sp3-codec-playing.txt`,
  `surface-pro3-audio-dump.txt` (Inhalt steckt in den Traces/Dumps bzw. in dieser Datei).
- A/B-Ergebnis eingetragen ✅, Test-Branches gelöscht.

---

## 8. Bisektion der Replay (2026-12-29, Hardware)

Alle Builds: **Boot mit Kopfhörer** + **Einstecken während Badger Maze** getestet.

| Branch | Deaktiviert | Ergebnis |
|---|---|---|
| `main` (`430f68f`) | – | ✅ |
| `ab/bisect-x-no-input` | G1 Input-Pins (`0x12/0x18`, Phase-1 `0x18/0x1d/0x1e`), G2 Selector `0x22`, G3 ADC `0x09` | ✅ |
| `ab/bisect-y-no-mixer` | G4 Loopback-Mixer `0x0b`, G5 Mixer `0x0c`/`0x0d` | ✅ |
| `ab/bisect-z-no-groups` | G1–G5 (32 Verbs) | ✅ |

| `ab/named-verbs` @ `078c35d` | wie Z, aber Phase 3 dedupliziert (doppelte `0x14`/`0x21`-Pin-Writes, HP-Amp `0x9000`/`0xA000`, zweites `0xC0` weg; Lautsprecher-Mute L/R → ein `0xB080`) | ❌ **Kopfhörer stumm** |
| `ab/named-verbs` @ `0d7cda0` | wie Z, benannte Verbs wire-exakt | ✅ → `main` |

| `ab/p3-p-spk-dedup` | `main` minus D1 (Lautsprecher-Pin-Wiederholung) + D4 (Lautsprecher-Mute R/L → `0xB080`) | ✅ |
| `ab/p3-q-hp-dedup` | `main` minus D2 (HP-Amp R/L nach Rampe) + D3 (HP Conn-Sel + `0xC0` Wiederholung) | ❌ |
| `ab/p3-r-no-hp-amp` | P minus D2 | ❌ |
| `ab/p3-s-no-hp-repeat` | P minus D3 | ✅ → `main` |
| `ab/hp-amp-t1-combined-after-c0` | Phase 3 R/L-Paar → kombiniertes `0xB000` nach `0xC0` (prüft H1 Position) | ❌ **Kopfhörer stumm** |
| `ab/hp-amp-t2-split-in-ramp` | Phase 3 R/L-Paar entfernt; Rampe Schritt 2 `0xB000` → R (`0x9000`) + L (`0xA000`) (prüft H2 Kanaltrennung) | ✅ → `main` |

→ G1–G5 sind überflüssig. `replay_linux_alc288` sendet die minimale Sequenz als **benannte Verbs**
(`ALC288_LINUX_PHASE1/3` und `send_raw_verbs` sind gelöscht).

**Entscheidender Hardware-Befund (H2 bewiesen per T1 ❌ / T2 ✅):** Der ALC288-Kopfhörer-Pin `0x21`
übernimmt kombinierte L+R-Amp-Writes (`0x0213_B000`) **nicht** – es sind getrennte Einzelkanal-Writes
R (`0x0213_9000`) + L (`0x0213_A000`) nötig. Die Position nach `0xC0` war hingegen bedeutungslos:
stehen die R/L-Writes direkt in Rampenschritt 2, entfallen die HP-Amp-Writes in Phase 3 komplett
(wire-exakt zu `ab/hp-amp-t2-split-in-ramp`, 163 Verbs im Fake identisch). Der Fake-ALC288 modelliert
diese Quirk jetzt kanalweise, sodass ein Rückfall auf `0xB000` in den Host-Tests sofort auffällt.
Alle Wiederholungen (D1, D3) und das getrennte Lautsprecher-Mute (D4) sind entfernt.
Phase 1 / `32 ms`-Settle wurden nicht weiter eingegrenzt.

Test-Branches `ab/bisect-*`, `ab/named-verbs`, `ab/p3-*` und `ab/hp-amp-*` danach gelöscht (lokal + `origin`).
