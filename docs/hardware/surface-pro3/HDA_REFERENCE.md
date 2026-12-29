# Surface Pro 3 – Intel HDA / Realtek ALC288 Bit-Referenz

Bitgenaue Referenz für die Audio-Hardware des Surface Pro 3, zusammengestellt aus der HDA-1.0a-Spezifikation,
den Linux-Referenzdaten in diesem Ordner ([`hda-trace/`](hda-trace/), [`headphone-dump/`](headphone-dump/)) und den
Hardware-Tests vom 2026-12-29. Ablauf & Historie: [`HEADPHONE_AUDIO.md`](HEADPHONE_AUDIO.md).

Hardware: Surface Pro 3 (`i7-4650U`), HDA-Controller PCI `00:1b.0` (`8086:9c20`), Codec-Adresse `0`,
Realtek **ALC288** (`vendor 0x10EC0288`, Subsystem `0x10EC0191`, Rev `0x100003`). Konstanten: [`regs.rs`](../../../drivers/intel-hda/src/regs.rs).

## 1. Verb-Encoding (CORB-Wort, 32 Bit)

```text
12-bit-Verb:  [31:28] Codec  [27:20] NID  [19:8] Verb (12 Bit)  [7:0]  Payload
 4-bit-Verb:  [31:28] Codec  [27:20] NID  [19:16] Verb (4 Bit)  [15:0] Payload
Beispiel 0x0217_07C0 = Codec 0, NID 0x21, Verb 0x707 (SET_PIN_WIDGET_CTRL), Payload 0xC0
```

| Verb | Name | Payload-Bits |
|---|---|---|
| `0x3` (4-bit) | `SET_AMP_GAIN_MUTE` | 15 Out · 14 In · 13 Links · 12 Rechts · 11:8 Index · 7 Mute · 6:0 Gain |
| `0xB` (4-bit) | `GET_AMP_GAIN_MUTE` | 15 Out(1)/In(0) · 13 Links(1)/Rechts(0) · 3:0 Index → Antwort 7 Mute, 6:0 Gain |
| `0x701` | `SET_CONNECT_SEL` | Index in der Connection-List |
| `0x705` / `0xF05` | `SET/GET_POWER_STATE` | 3:0 Soll (`0`=D0, `3`=D3) · Antwort 7:4 Ist · Bit 10 `PS-SettingsReset` |
| `0x707` / `0xF07` | `SET/GET_PIN_WIDGET_CTRL` | 7 HP-Enable · 6 Out-Enable · 5 In-Enable · 2:0 VRef (`4` = 80 %) |
| `0x708` | `SET_UNSOLICITED_ENABLE` | 7 Enable · 5:0 Tag (`0x81` = an, Tag 1) |
| `0x70C` | `SET_EAPD_BTL` | 1 EAPD (externer Amp an) |
| `0xF09` | `GET_PIN_SENSE` | Antwort Bit 31 Presence (`PIN_SENSE_PRESENCE`) |
| `0x5`/`0x4`/`0xC` (4-bit) | Realtek COEF Index / Set / Get (NID `0x20`) | 16-Bit-Wert; `COEF 0x10` Bit 9 wird gelöscht; `COEF 0x67` Bit 0 ist **read-only** |

Amp-Payload-Spickzettel: `0xB000` Out R+L unmute · `0xB080` Out R+L mute · `0x9000` Out R · `0xA000` Out L.

## 2. Widget-Map (aus `headphone-dump/sp3-codec-*.txt`)

| NID | Typ | Rolle auf SP3 | Relevantes |
|---|---|---|---|
| `0x01` | AFG | Audio Function Group | Firmware übergibt `0x400` (PS-SettingsReset) |
| `0x02` | DAC | Kopfhörer-DAC | Amp-Out 0x7F Schritte |
| `0x03` | DAC | Lautsprecher-DAC | Amp-Out 0x7F Schritte |
| `0x0c` | Mixer | → HP-Pfad (`0x21` Conn-Sel `0`) | In-Amp nur Mute |
| `0x0d` | Mixer | → Lautsprecher-Pfad (`0x14` Conn-Sel `1`) | In-Amp nur Mute |
| `0x14` | Pin | **interner Lautsprecher** (`0x90170110`) | Out + EAPD, Amp-Out nur Mute |
| `0x17` | Pin | unbenutzt (`0x411111f0`) | EAPD wird trotzdem gesetzt (Linux-Parität) |
| `0x18` | Pin | Combo-Mic (`0x03a11030`) | `IN|VREF_80`, Unsol `0x82` |
| `0x21` | Pin | **3,5-mm-Kopfhörer** (`0x03211020`) | `OUT HP Detect`, Amp-Out **nur Mute** (`nsteps=0`), Unsol `0x81` |
| `0x12` | Pin | internes Mic | – |
| `0x09`, `0x22` | ADC, Selector | Aufnahme | laut Bisektion für Wiedergabe irrelevant |
| `0x20` | Vendor | Realtek COEF-Register | – |

## 3. Controller-Register (Auszug)

| Register | Bits | Verwendung |
|---|---|---|
| `GCTL` (`0x08`) | 0 `CRST` · 8 `UNSOL` | Reset verlassen + unsolicited Responses annehmen (Linux-Parität, funktional ungenutzt) |
| `STATESTS` (`0x0E`) | je Codec 1 Bit | Codec-Erkennung |
| CORB/RIRB | `CORBWP`/`RIRBWP`, `RIRBSTS` | Verb-Transport; unsolicited RIRB-Einträge (`resp_ex` Bit 4) werden übersprungen |

## 4. Timing

`32 ms` Pin-Parken → `GET_PIN_SENSE` · HP-Rampe `0x40` → `80 ms` → `0x9000` + `0xA000` (R/L getrennt) → `80 ms` → `0xC0` ·
AFG `D0` + `20 ms` Settle (kein D3-Zyklus mehr, `47f7909`).

## 5. Auf Hardware bewiesene Regeln

- **Pin `0x21` ignoriert kombinierte L+R-Amp-Writes (`0x0213_B000`)** – zum Unmuten sind getrennte
  Einzelkanal-Writes R (`0x0213_9000`) + L (`0x0213_A000`) nötig (bewiesen per A/B T1 ❌ / T2 ✅,
  Details in [`HEADPHONE_AUDIO.md`](HEADPHONE_AUDIO.md) §8). In Rampenschritt 2 platziert entfallen
  die Phase-3-HP-Amp-Writes komplett.
- Eingangs-Pins, Selector `0x22`, ADC `0x09`, Mixer-Amps `0x0b/0x0c/0x0d` sind für die Wiedergabe irrelevant.
- AFG-`D3`-Zyklus beim Boot ist unnötig; direktes `D0` reicht.
- `GCTL.UNSOL` allein behebt nichts (bleibt aus Linux-Parität gesetzt).
