# Surface Pro 3 – Headphone Jack Switching Handoff (`Realtek ALC288`)

## 1. Current Status (Confirmed on Real Hardware)

**Target Device:** Microsoft Surface Pro 3 (`Core i7-4650U`, Haswell-ULT + Lynx Point-LP PCH, BIOS `3.11.2650`)
**Audio Controller:** `00:1b.0` Intel 8 Series / Lynx Point-LP HD Audio (`8086:9c20`, rev `04`)
**Audio Codec:** Realtek **ALC288** (`Vendor Id: 0x10ec0288`, `Subsystem Id: 0x10ec0191`, `Revision: 0x100003`, Address `0`)

### What ALREADY Works on Real Surface Pro 3 Hardware
- **Controller wake & DMA:** `00:1b.0` wakes from `D3hot -> D0`, clears `TCSEL (0x44)` & `CGCTL (0x48)`, initializes CORB/RIRB with exact-width (`8`/`16`/`32`-bit) MMIO, and runs Output Stream 0 (`SD4 @ 0x100`) at exact `48 kHz` (`lpib=0->3c0` in `5 ms`).
- **Audible Speaker Sound:** Internal speakers (`Pin 0x14`) play clear, audible Pac-Man sound after adding:
  1. `clflush` + `mfence` in `kernel/adapters/x86_64/src/hda_hw.rs` (`flush_dma_cache_lines` on `write_bytes` / `zero_page`) for non-snooped isochronous PCM DMA (`SDnCTL_HI = 0x14`, `TP = 1`).
  2. Realtek ALC288 `COEF 0x10` bit 9 clear (`Node 0x20`, `alc_fill_eapd_coef`) in `drivers/intel-hda/src/codec.rs`.
- **Graphical Volume Bar:** Status Pill top-left displays volume (`75%` / `MUTE`) and adjusts via `Alt+Space` quick actions (`volume up`/`down`/`mute` or `lauter`/`leiser`/`stumm`) as well as PS/2 & USB HID volume keys. *(Note: Surface Pro 3 physical side volume buttons are ACPI `MSHW0028` / `VGBI` Notify events and require an AML/ACPI Notify path, separate from audio output.)*

### What Still Does NOT Work — **CRITICAL FINDING**
- **Jack detection (`GET_PIN_SENSE` on `Pin 0x21`) and speaker muting WORK!**
  - Proof from real hardware:
    - Boot with headphones **unplugged** → internal speakers play Pac-Man audibly.
    - Boot with headphones **plugged in** → internal speakers are **silent** (proving `GET_PIN_SENSE(0x21)` detected the plug at boot, set `out=hp`, and muted `Pin 0x14`), **AND headphones are also silent**!
- **Exact narrowed-down bug:** The **headphone analog output path itself (`DAC 0x02 → Mixer 0x0c → Pin 0x21` / Realtek ALC288 headphone amp & combo-jack COEFs on `Node 0x20`)** produces no audio out of cold reset, even though jack detection and speaker muting already trigger!
  - *(Secondary check once headphone audio works: verify whether plugging/unplugging live during `pump()` also triggers the switch reliably or needs `clflush` in `read_bytes`.)*

---

## 2. Known ALC288 Codec Topology (from `sp3-codec-playing.txt`)

Reference dumps already in repo root:
- `surface-pro3-audio-dump.txt` – Linux idle dump
- `sp3-codec-playing.txt` – Linux dump while playing `speaker-test` over internal speakers
- `SURFACE_PRO3_AUDIO_HANDOFF.md` – original audio bring-up handoff

Key ALC288 nodes from `sp3-codec-playing.txt`:
- **AFG:** `Node 0x01` (`D0`)
- **DACs:**
  - `Node 0x02` (`Headphone Playback Volume`, `wcaps 0x41d`, `Amp-Out ofs=0x7f nsteps=0x7f mute=0`)
  - `Node 0x03` (`Speaker Playback Volume`, `wcaps 0x41d`, `Amp-Out ofs=0x7f nsteps=0x7f mute=0`)
- **Mixers:**
  - `Node 0x0c` (`Connection: 0x02, 0x0b`, `Amp-In mute=1`)
  - `Node 0x0d` (`Connection: 0x03`, `Amp-In mute=1`)
- **Analog Output Pins:**
  - **`Node 0x14` (Internal Speaker):**
    - `Pin Default 0x90170110: [Fixed] Speaker at Int N/A`
    - `Pincap 0x00010010: OUT EAPD`, `EAPD 0x2`
    - `Amp-Out caps: ofs=0x00, nsteps=0x00, mute=1`
    - `Pin-ctls: 0x40: OUT`
    - `Connection: 0x0c, 0x0d*` *(Linux uses `0x0d -> DAC 0x03`)*
  - **`Node 0x21` (3.5 mm Combo Headphone Jack):**
    - `Pin Default 0x03211020: [Jack] HP Out at Ext Left`
    - `Pincap 0x0000001c: OUT HP Detect`
    - `Amp-Out caps: ofs=0x00, nsteps=0x00, mute=1`
    - `Pin-ctls: 0xc0: OUT HP`, `Unsolicited: tag=01, enabled=1`
    - `Connection: 0x0c*, 0x0d` *(Linux uses `0x0c -> DAC 0x02`)*
- **Other Notable Nodes in Linux Dump:**
  - `Node 0x18` (`[Jack] Mic at Ext Left`, `Pin-ctls: 0x24: IN VREF_80`, `Unsol tag=02`) — shared 3.5 mm combo jack mic pin.
  - `Node 0x17` & `Node 0x1a` (`[N/A]` pins, but note Linux/BIOS still had `EAPD 0x2` set on both!).
  - `Node 0x20` (`Vendor Defined Widget`, `Processing caps: ncoeff=127`) — Realtek COEF register bank controlling EAPD, headphone amp, and combo-jack switch/detection.
  - `GPIO`: all 8 GPIOs had `enable=0` during speaker playback in Linux.

---

## 3. Current Code State (Clean Speaker Audio Preserved)

All code below compiles cleanly and passes `cargo xtask verify-host`:
- `drivers/intel-hda/src/regs.rs`:
  - `VERB_GET_PIN_SENSE (0xF09)`, `PIN_SENSE_PRESENCE (1 << 31)`, `HdaVerb::mute_output_amp(codec, nid)` (`0xB080`) ready for re-enabling jack switching once ALC288 headphone output is solved.
  - `VERB4_SET_COEF_INDEX (0x5)`, `VERB4_GET_PROC_COEF (0xC)`, `VERB4_SET_PROC_COEF (0x4)`, `REALTEK_COEF_NID (0x20)`.
- `drivers/intel-hda/src/codec.rs`:
  - `HdaCodec::apply_vendor_eapd_coef`: clears bit 9 of `Node 0x20 / COEF 0x10` for `0x10EC_0288 | 0x10EC_0298`.
  - `HdaCodec::configure_output`: 2-pass Jack-first ordering binds `Pin 0x21 -> 0x0c -> DAC 0x02` and `Pin 0x14 -> 0x0d -> DAC 0x03` (matching Linux ALC288), leaving speakers unmuted for clean playback until headphone output COEFs are added.
- `drivers/intel-hda/src/driver.rs`:
  - **Important lesson learned (doubled/echoing Pac-Man audio regression, now reverted):** A synchronous `16_384`-iteration `GET_PIN_SENSE` CORB/RIRB poll inside `IntelHdaDriver::pump()` stalled `pump()` beyond the `42.7 ms` PCM lead window (`TARGET_LEAD_BYTES`), causing hardware `SDnLPIB` to overrun and replay the cyclic `85.3 ms` PCM ring buffer (audible doubled/echoing Pac-Man sound) AND failing runtime hot-plug detection.
  - Runtime jack polling has been **removed from `pump()`** so speaker audio is clean and stutter-free again. Next time, any runtime `GET_PIN_SENSE` polling MUST be **non-blocking** (submit verb in one `pump()` call, check `RIRBWP` in the next `pump()` call — **0 ms stall**!) and include `clflush` in `HardwareHdaDmaPool::read_bytes`.

---

## 4. Narrowed-Down Root Cause (Why `Pin 0x21` Headphone Output Is Silent)

Because booting with headphones plugged in **mutes the speakers** (proving `GET_PIN_SENSE(0x21)` returns presence = `1` and `apply_route(..., true)` runs!), the bug is **definitely inside the ALC288 headphone output path** (`DAC 0x02 → Mixer 0x0c → Pin 0x21` / Realtek `Node 0x20` COEFs):

1. **#1 Primary Suspect — Missing Realtek ALC288 Headphone Amp / Combo-Jack `COEF`s (`Node 0x20`):**
   - After `GCTL.CRST=0` cold reset, we currently ONLY clear bit 9 of `COEF 0x10` (which unlocked the speaker EAPD/amp).
   - Linux `sound/pci/hda/patch_realtek.c` (`ALC269_TYPE_ALC286` / `0x10ec0288`) initializes additional `Node 0x20` COEF registers for the **headphone capless amp** and **3.5 mm combo-jack TRS/CTIA ground switch** (indices such as `0x45`, `0x4f`, `0x1b`, `0x36`, `0x06`, `0x08`, `0x09`, `0x0d`, `0x38`). Without those COEFs, the combo-jack headphone sleeve/ground switch or headphone output stage remains disconnected/powered down out of cold reset!
2. **#2 Suspect — `Pin 0x17` / `Pin 0x1a` EAPD or `Pin 0x18` VREF Interaction:**
   - In `sp3-codec-playing.txt`, Linux/BIOS had `EAPD 0x2` enabled on `Pin 0x14`, `Pin 0x17`, and `Pin 0x1a`, plus `Pin-ctls: 0x24: IN VREF_80` on combo-mic `Pin 0x18`. Check `sp3-codec-headphones.txt` to see whether any auxiliary pin, EAPD, or GPIO changes when headphones play.
3. **#3 Suspect — `DAC 0x02` (`0x0c`) vs `DAC 0x03` (`0x0d`) / `Amp-Out` or `Pin-ctls` Verification:**
   - Compare `Node 0x02`, `Node 0x0c`, and `Node 0x21` in `sp3-codec-headphones.txt` against what `codec.rs` writes (`stream=1`, `fmt=0x0011`, `Amp-Out=0x7f`, `Mixer 0x0c in0=0x00`, `Pin 0x21 sel=0`, `Amp-Out=0x00`, `Pin-ctls=0xC0`).
4. **#4 Secondary Check (Live Plug/Unplug During `pump()`):**
   - Remember earlier: plugging in headphones *after* booting kept speakers playing! That means TWO separate things happened:
     1. At boot (`probe_and_init`), `GET_PIN_SENSE(0x21)` worked (muted speakers), proving `Pin 0x21` audio output itself needs ALC288 COEF/pin setup.
     2. During runtime (`pump()`), when booted unplugged, `apply_route` had written `PIN_WIDGET_CTRL = 0x00` to `Pin 0x21` (unlike Linux, which keeps `Pin 0x21` at `0xC0: OUT HP` and mutes ONLY `Amp-Out [0x80 0x80]`) AND `HardwareHdaDmaPool::read_bytes` had no `clflush` before reading RIRB — either of which can prevent live hot-plug detection after boot!

---

## 5. Exact Data Needed From the Surface Pro 3 (Zero-Guessing Checklist)

To eliminate all guesswork next time, collect the following **5 concrete items** from the Surface Pro 3 (takes ~1 minute total):

### From Linux on the Surface Pro 3

1. **`sp3-codec-headphones.txt`** — Full ALC288 codec state **while 3.5 mm headphones are plugged in and audibly playing**:
   ```bash
   # Find the ALC288 codec file (usually card1/codec#0):
   grep -l ALC288 /proc/asound/card*/codec#*

   # Plug in headphones, play audio (e.g. speaker-test -c 2 -t wav -l 1), and capture:
   cat /proc/asound/card1/codec#0 > sp3-codec-headphones.txt
   ```
   *Why:* Shows exact `Pin-ctls`, `Amp-Out vals`, `EAPD`, `Converter`, `Connection`, `Power`, and `GPIO` state when headphones actually produce sound.

2. **`sp3-coefs-speakers.txt` & `sp3-coefs-headphones.txt`** — Full `Node 0x20` Realtek COEF bank (`0x00..0x7f`) in both states (needs `alsa-tools` / `hda-verb`):
   ```bash
   # Match /dev/snd/hwC1D0 to the card number found above (card1 -> hwC1D0):
   DEV=/dev/snd/hwC1D0

   dump_coefs() {
     for i in $(seq 0 127); do
       sudo hda-verb "$DEV" 0x20 SET_COEF_INDEX "$i" >/dev/null
       val=$(sudo hda-verb "$DEV" 0x20 GET_PROC_COEF 0x0 | awk '/^result/{print $3}')
       printf "coef 0x%02x = %s\n" "$i" "$val"
     done
   }

   # (a) Headphones UNPLUGGED (speakers playing):
   dump_coefs > sp3-coefs-speakers.txt

   # (b) Headphones PLUGGED IN (headphones playing):
   dump_coefs > sp3-coefs-headphones.txt
   ```
   *Why:* Reveals **every single Realtek ALC288 vendor register bit** that enables the 3.5 mm combo-jack headphone amplifier, ground switch (CTIA/TRS), and jack detection — zero trial-and-error.

3. **Raw `GET_PIN_SENSE` responses (unplugged vs. plugged in)** + **headphone plug type** (3-pole TRS stereo headphones vs. 4-pole TRRS headset with mic):
   ```bash
   # Run ONCE unplugged, and ONCE plugged in:
   {
     echo "=== 0x21 (HP) ==="
     sudo hda-verb "$DEV" 0x21 GET_PIN_SENSE 0x0
     echo "=== 0x18 (Mic) ==="
     sudo hda-verb "$DEV" 0x18 GET_PIN_SENSE 0x0
   } > sp3-pin-sense.txt
   ```
   *Why:* Confirms whether presence detect (`bit 31 = 0x80000000`) toggles on `Pin 0x21`, `Pin 0x18`, or both, and whether impedance/combo-jack sensing behaves differently for TRS vs. TRRS plugs.

4. **PCI config space while headphones are playing** (quick sanity check for any controller/GPIO changes):
   ```bash
   sudo lspci -s 00:1b.0 -xxxx > sp3-pci-headphones.txt
   ```

### From Badger OS on the Surface Pro 3

5. **Already confirmed in Badger OS Live Demo:**
   - Booting with headphones **unplugged** → speakers play Pac-Man cleanly.
   - Booting with headphones **already plugged in** → **speakers are muted/silent** AND **headphones are silent** (proving `GET_PIN_SENSE(0x21)` detected the plug at boot and muted `Pin 0x14`, while `Pin 0x21` headphone audio output itself is still missing its ALC288 COEF/pin setup).
   - Plugging in headphones *after* booting unplugged did not mute speakers (likely because `apply_route` cleared `Pin 0x21` `PIN_WIDGET_CTRL=0x00` and/or `read_bytes` lacks `clflush` for runtime RIRB reads).

---

## 6. Recommended Next Debugging Plan in Badger OS

1. **Diff `sp3-codec-playing.txt` vs `sp3-codec-headphones.txt` and `sp3-coefs-speakers.txt` vs `sp3-coefs-headphones.txt`:**
   - Immediately reveals exact pin controls, amp values, EAPD bits, and any `Node 0x20` COEF values needed for `Pin 0x21` headphone output and jack sense.
2. **Test keeping `PIN_WIDGET_CTRL` enabled (`0xC0` on `0x21`, `0x40` on `0x14`) and switching via `Amp-Out` mute/unmute only** (matching `sp3-codec-playing.txt` where `Pin 0x21` stays `0xc0: OUT HP` with `Amp-Out [0x80 0x80]`).
3. **Add `clflush` before `read_volatile` in `HardwareHdaDmaPool::read_bytes`** (`kernel/adapters/x86_64/src/hda_hw.rs`) so runtime RIRB polling can never observe stale cached responses.
4. **Print raw `sense=XXXXXXXX` (`GET_PIN_SENSE(0x21)`) in the boot diagnostic line** (since booting with headphones already plugged in does **not** fix it, seeing raw `sense` + `out=hp|spk` at boot immediately proves whether cold-reset jack detection or headphone analog enable is failing) and optionally add a temporary `Alt+Space` command to force headphone output independently of jack sensing.

---

## 7. Build & Verification Notes

- **Host verification (runs inside workspace/container):**
  ```bash
  cargo fmt && cargo xtask verify-host
  ```
- **USB Live Demo image (run on user's host where `x86_64-unknown-none` target is installed):**
  ```bash
  cargo xtask usb-image --release
  ```
- **Architecture rules (`/workspace/AGENTS.md`):**
  - Keep `drivers/intel-hda` strictly `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap (`R8`), `<= 5` fields per struct (`R14`), no generic decorator towers (`R15`).
  - Isolate any `unsafe` (`read_volatile`/`write_volatile`/`clflush`) strictly inside `kernel/adapters/x86_64/src/hda_hw.rs`.
