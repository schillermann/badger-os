# I²C-HID Touchscreen Support Plan (`x86_64` / Surface Pro 3)

**Goal:** Enable single-finger touchscreen tap (`InputEvent::PointerClick`) and cursor tracking (`PointerMoved`) on `x86_64` bare metal — specifically for the **Microsoft Surface Pro 3** (`NTRG0001:01` / `1B96:1B05` behind Intel Haswell LPSS DesignWare I²C `INT33C2`–`INT33C3`) and any standard ACPI `PNP0C50` HID-over-I²C touchscreen — with zero changes to `badger-compositor`, `badger-desktop`, or `badger-usb-xhci`.

**Governing Principles & Rules:** [G2](../PRINCIPLES.md#g2), [G3](../PRINCIPLES.md#g3), [G4](../PRINCIPLES.md#g4), [G5](../PRINCIPLES.md#g5) — `R3`, `R8`, `R10`, `R14`, `R15`, `R16`.

> **Hardware Fact:** Unlike older tablets, the Surface Pro 3's N-trig DuoSense touchscreen is **not USB**. It is a standard **Microsoft HID-over-I²C (`PNP0C50`)** device attached to an **Intel Lynx Point-LP Synopsys DesignWare I²C** controller (`INT33C2`/`INT33C3` via ACPI MMIO, or PCI `8086:9c61`/`8086:9c62`). Pure programmed-I/O MMIO is required — **zero DMA** and **zero `unsafe`** inside the driver crate.

---

## Scope & Strict Non-Goals (Keep It Simple)

- **In scope:**
  - Single-finger **tap** (rising edge of `Tip Switch` → `InputEvent::PointerClick { x, y }`) and **cursor tracking** while finger is held (`PointerMoved { x, y }`).
  - Pure polling over Synopsys DesignWare I²C MMIO (same polling model as `badger-usb-xhci`).
  - Standard HID-over-I²C 1.0 protocol + minimal single-pass HID Digitizer report format parser.
  - Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap driver crate (`drivers/i2c-hid`) with deterministic host tests (`FakeMmioBus`, `FakeI2cBus`).
- **Explicitly out of scope (avoid unnecessary complexity):**
  - No full ACPI AML interpreter (reuse the sliding-window byte scanner pattern of `scan_dsdt_s5` in `acpi.rs`; no `_DSM` AML parsing).
  - No Intel PCH GPIO controller or `GpioInt` IRQ routing.
  - No multi-touch gestures, drag-and-drop semantics (`InputEvent` only has `PointerClick`), stylus/pen pressure, palm rejection, hotplug, I²C DMA, or on-screen keyboard.
  - No changes to `badger-compositor`, `badger-desktop`, or `badger-usb-xhci`.

---

## Phase 1: ACPI & PCI Discovery (`kernel/adapters/x86_64-hal`)

Extend existing firmware discovery without adding an AML interpreter or bloating `AcpiBoardTopology` (`R10`, `R14`).

- [x] **Immutable domain value objects in [`acpi.rs`](../../kernel/adapters/x86_64-hal/src/acpi.rs):**
  - `I2cBusAffinity`: `enum I2cBusAffinity { Bus(u8), Any }` with `matches(self, bus_index: u8) -> bool` (no nullable `Option<u8>` fields).
  - `AcpiI2cHost`: validated non-zero, 4 KiB-aligned `mmio_phys: u64`, optional `pmcsr_phys: u64` (second `Memory32Fixed` / LPSS PCI-config window for D3hot→D0 wake, `0` if absent or represented as explicit enum), and `bus_index: u8`; method `matches(self, affinity: I2cBusAffinity) -> bool`.
  - `AcpiI2cHidTarget`: validated 7-bit I²C address (`0x03..=0x77` — invalid addresses unrepresentable) + `I2cBusAffinity`. **No** `hid_desc_reg` field (skip fragile `_DSM` AML scanning; probe read-only candidates in Phase 2 instead).
- [x] **Bounded storage in `AcpiBoardTopology`:**
  - Add fixed-capacity slots `MAX_I2C_HOSTS = 4` and `MAX_I2C_HID_TARGETS = 2` (keeps `Copy` footprint lean).
- [x] **Zero-heap DSDT/SSDT byte scan (`acpi.rs`):**
  - Scan `DSDT` (and `SSDT` entries in `XSDT`) using the existing sliding-window pattern (`scan_dsdt_s5`):
    - Match Intel LPSS I²C IDs (`INT33C2`, `INT33C3`) → extract non-zero `Memory32Fixed` (`0x86`) BAR0 (and optional BAR1 for `PMCSR`). Reject `mmio_phys == 0` (dynamic `_CRS` templates).
    - Match HID-over-I²C IDs (`PNP0C50`, `NTRG0001`) → extract `I2cSerialBus` / `I2cSerialBusV2` (`0x8E`, type `0x01`) 7-bit address and bus hint (`I2C0`/`I2C1` → `I2cBusAffinity::Bus(0|1)` else `Any`).
- [x] **PCI ECAM fallback in [`pci.rs`](../../kernel/adapters/x86_64-hal/src/pci.rs):**
  - Add `PciEcamScanner::find_lpss_i2c_controllers` matching Intel Lynx Point-LP LPSS I²C (`8086:9c61`, `8086:9c62`, BAR0 + PCI `PMCSR` at `+0x84`) in case firmware exposes them in PCI mode or DSDT `_CRS` holds `0`.

---

## Phase 2: Pure Safe `drivers/i2c-hid` Crate (`badger-i2c-hid`)

One lean `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap crate with small polymorphic contracts and code-free primary constructors (`R3`, `R8`, `R14`, `R15`).

### 2.1 Bus Contract (`drivers/i2c-hid/src/i2c.rs`)
- [x] Immutable validated `I2cAddress` (`0x03..=0x77`).
- [x] Typed `I2cFault` (`Timeout`, `Nack`, `ArbitrationLost`, `Bus(BusFault)`, `InvalidDescriptor`, `UnsupportedReport`).
- [x] Crisp 3-method dyn-compatible contract (`<= 5` methods, no ambiguous empty-slice multiplexer):
  ```rust
  pub trait I2cBus {
      fn write(&mut self, addr: I2cAddress, data: &[u8]) -> Result<(), I2cFault>;
      fn read(&mut self, addr: I2cAddress, buf: &mut [u8]) -> Result<(), I2cFault>;
      fn write_read(&mut self, addr: I2cAddress, write: &[u8], read: &mut [u8]) -> Result<(), I2cFault>;
  }
  ```
- [x] Deterministic `FakeI2cBus` for host unit tests.

### 2.2 Synopsys DesignWare I²C Master (`drivers/i2c-hid/src/designware.rs`)
- [x] `DesignWareI2c<'a, M: MmioBus>` implementing `I2cBus` with `&'a dyn NanoClock` (reusing `badger-x86_64`'s `MmioBus` & `NanoClock`, zero DMA).
- [x] **Intel Haswell LPSS bring-up safety:**
  - Wake controller from **D3hot → D0** via optional `PMCSR` (`+0x84`, clear bits `[1:0]`) before touching MMIO registers.
  - Release Intel LPSS private reset (`+0x804` `PRV_RESETS = 0b11`) when LPSS private block is active, without clobbering existing `PRV_CLOCK_PARAMS` (`+0x800`).
  - Verify `IC_COMP_TYPE == 0x4457_0140` (Synopsys DesignWare signature) before issuing transfers.
  - **Preserve firmware `IC_SDA_HOLD` (`+0x7C`) and SCL timing (`FS_SCL_HCNT`/`LCNT`)** when non-zero; fall back to safe 400 kHz Fast Mode counts only if zero.
- [x] **Robust polling transfer & NACK recovery:**
  - Program `IC_TAR`, stream TX/RX FIFO with `RESTART`/`STOP` flags under bounded `NanoClock` timeouts.
  - On `TX_ABRT`, always read `IC_CLR_TX_ABRT` (`+0x54`) to unfreeze the TX FIFO and return `Err(I2cFault::Nack)` / `ArbitrationLost`.

### 2.3 Behavioral HID-over-I²C Descriptor (`drivers/i2c-hid/src/descriptor.rs`)
- [x] Immutable `I2cHidDescriptor` — **tell, don't ask** (no passive 10-getter DTO):
  - `from_bytes(raw: &[u8; 30]) -> Result<Self, I2cFault>` validating `wHIDDescLength == 0x001E`, `bcdVersion == 0x0100`, non-zero register addresses, and `wMaxInputLength <= 256`.
  - Protocol-speaking methods:
    - `power_on_cmd(&self) -> [u8; 4]`
    - `reset_cmd(&self) -> [u8; 4]`
    - `report_desc_reg_bytes(&self) -> [u8; 2]`
    - `report_desc_len(&self) -> usize`
    - `input_frame_len(&self) -> usize`

### 2.4 Single-Pass HID Digitizer Report Format (`drivers/i2c-hid/src/report.rs`)
- [x] Immutable value objects: `BitField`, `AxisRange`, `TouchContact { tip_down: bool, x: u32, y: u32 }`, and `TouchReportFormat` (no separate `TouchReportDecoder` `-er` class).
- [x] Secondary constructor `TouchReportFormat::from_hid_descriptor(bytes: &[u8]) -> Result<Self, I2cFault>`:
  - Linear scan with a tiny 4-slot `Push (0xA4)` / `Pop (0xB4)` global-item stack; resets Local items (`Usage`, `UsageMin`, `UsageMax`) after every Main item.
  - Targets top-level **`Digitizer (0x0D)` → `Touch Screen (0x04)`** collection only (ignores Pen `0x02`, Device Config `0x0E`, Mouse, etc.).
  - Ignores `Feature (0xB1)` and `Output (0x91)` items; tracks bit offsets strictly on `Input (0x81)` items per Report ID.
  - **Locks onto Finger slot #1** (`Tip Switch 0x0D/0x42`, `X 0x01/0x30`, `Y 0x01/0x31` with `LogicalMin..=LogicalMax`) and ignores Finger slots `2..N` so later slots never overwrite contact #0.
- [x] `TouchReportFormat::decode_contact(&self, report_payload: &[u8], width: u32, height: u32) -> Option<TouchContact>`:
  - Verifies optional Report ID byte (`report_payload[0] == expected_id`) so Pen/Config frames are cleanly ignored.
  - Scales `(raw_x, raw_y)` to `(width, height)` via overflow-free `u64` integer math.

### 2.5 Polling Driver (`drivers/i2c-hid/src/touch.rs`)
- [x] Semantic output enum `TouchEvent { Tap { x: u32, y: u32 }, Move { x: u32, y: u32 } }`.
- [x] `I2cHidTouch<B: I2cBus>` (≤ 5 cohesive fields: `bus`, `addr`, `descriptor`, `format`, `screen + tip_down`):
  - **Code-free primary constructor:** `I2cHidTouch::new(bus, addr, descriptor, format, width, height) -> Self` (lets `poll()` unit tests construct directly without scripting a handshake).
  - **Explicit handshake factory:** `I2cHidTouch::initialize(bus, addr, clock, width, height) -> Result<Self, I2cFault>`:
    1. Probe safe read-only `wHIDDescRegister` candidates `[0x0001, 0x0020, 0x0000]` via `bus.write_read(...)` until `I2cHidDescriptor::from_bytes` succeeds.
    2. Write `descriptor.power_on_cmd()`, then `descriptor.reset_cmd()`.
    3. Poll/drain reset sentinel (`0x0000`) with a **300 ms** timeout (`NTRG0001` requires 100–300 ms after reset).
    4. Read `descriptor.report_desc_len()` bytes into a fixed `[u8; 2048]` stack buffer and build `TouchReportFormat::from_hid_descriptor(...)`.
    5. Delegate to `Self::new(...)`.
  - **`poll(&mut self) -> Option<TouchEvent>`:**
    - Uses a **`[u8; 256]`** stack buffer and reads the **full `descriptor.input_frame_len()`** (never truncating `NTRG0001`'s 66–128 byte multi-touch frames!).
    - Treats `Err(I2cFault::Nack)` and empty/invalid lengths (`0x0000`, `0xFFFF`, `len < 3`, `len > frame_len`) as idle (`None`).
    - Decodes `&buf[2..len]` via `format.decode_contact(...)`:
      - Rising edge (`!was_down && tip_down`) → `Some(TouchEvent::Tap { x, y })`.
      - Held & moved (`was_down && tip_down && moved`) → `Some(TouchEvent::Move { x, y })`.
      - Release (`!tip_down`) → clears `tip_down`, returns `None`.

---

## Phase 3: Thin `x86_64` Adapter Wiring (`kernel/adapters/x86_64`)

Keep hardware-specific wiring thin, encapsulated, and strictly within `R15`'s generic-depth limit (`<= 2` layers).

- [x] **New [`i2c_hid_hw.rs`](../../kernel/adapters/x86_64/src/i2c_hid_hw.rs)** (mirroring [`xhci_hw.rs`](../../kernel/adapters/x86_64/src/xhci_hw.rs)):
  - Named bus envelope `struct X86DesignWareI2c(DesignWareI2c<'static, BoundedMmio<HardwareMmioBus>>)` implementing `I2cBus` (generic depth 2, `R15`).
  - Named input envelope `pub(crate) struct X86I2cTouchInput` wrapping `I2cHidTouch<X86DesignWareI2c>` + `cursor: (u32, u32)` + lightweight poll divider (poll every 2nd tick ≈ 50 Hz so idle I²C reads never burn CPU).
  - Discovery object `X86I2cTouchDiscovery::new(phys_offset, topology).attach(width, height) -> Option<X86I2cTouchInput>` trying ACPI-discovered hosts (falling back to PCI ECAM `8086:9c61`/`9c62`) and matching `AcpiI2cHidTarget`s.
- [x] **Clean input multiplexing in [`display.rs`](../../kernel/adapters/x86_64/src/display.rs):**
  - Keep `ConsoleInput` focused on pointer/event delivery (`next_event`, `cursor`, `set_cursor`), and route `sync_layout` only to keyboard-capable sources (`ps2_input`, `usb_input`) so the touchscreen carries no dead `sync_layout` method.
  - Expand `CombinedConsoleInput` from 2 to 3 optional sources (`[ps2, usb, i2c_touch]`), keeping cursor coordinates synchronized across all active sources.
- [x] **Concise boot diagnostic line (`lib.rs` / `i2c_hid_hw.rs`):**
  - Log discovered I²C host MMIO, target address, and init result (or fault reason) on early boot console / serial so real Surface Pro 3 hardware bring-up is immediately observable without guesswork.

---

## Phase 4: Deterministic Host Verification & Hardware Smoke Check (`R16`)

- [x] **`badger-x86_64` unit tests (`acpi.rs`, `pci.rs`):**
  - Synthetic DSDT/SSDT AML snippets covering `INT33C3` (`Memory32Fixed` BAR0 + BAR1, plus rejected `0x0` dynamic `_CRS`), `NTRG0001`/`PNP0C50` (`I2cSerialBus` 7-bit address + bus affinity), and PCI ECAM `8086:9c62` fallback.
- [x] **`badger-i2c-hid` unit tests:**
  - `DesignWareI2c` against `FakeMmioBus`: D3hot→D0 `PMCSR` wake, `IC_COMP_TYPE` verification, `IC_SDA_HOLD` preservation, `write`/`read`/`write_read`, `IC_CLR_TX_ABRT` recovery on NACK, timeout fault.
  - `I2cHidDescriptor`: valid 30-byte descriptor + rejected invalid lengths/versions/oversized frames, exact `power_on_cmd` & `reset_cmd` wire bytes.
  - `TouchReportFormat`: realistic N-trig multi-collection descriptor (Pen + 5-finger Touch Screen + `Push`/`Pop` + Report ID) proving Pen reports are ignored, Finger #1 is tracked, Finger #2..5 do not overwrite Finger #1, and coordinates scale cleanly to `2160×1440`.
  - `I2cHidTouch`: fast `new()`-based `poll()` tests (empty `0x0000`, NACK = idle, rising-edge `Tap`, held `Move`, release) + full `initialize()` handshake test against `FakeI2cBus`.
- [x] **End-to-end host simulation (`adapter-linux-sim`):**
  - Feed decoded `TouchEvent::Tap` into `GatedDesktop` to verify tapping a desktop control triggers the expected UI action.
- [ ] **Full verification & live Surface Pro 3 test:**
  - [x] `cargo xtask verify-host`
  - [ ] `cargo xtask build-limine-x86_64 --release` & `cargo xtask usb-image --release` *(requires `x86_64-unknown-none` target)*
  - [ ] Boot USB stick on `Microsoft Surface Pro 3 (Core i7-4650U)` and verify finger taps interact with the Live-Demo desktop.
