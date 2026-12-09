# Badger OS – Architecture Specification

This document defines the core architectural direction of **Badger OS**: an architecture-independent, capability-secured microkernel operating system in Rust designed to safely execute untrusted applications **and** untrusted third-party device drivers.

## Target Devices

Because drivers, compositors, and system services live in user space and are composed via declarative capability manifests, Badger OS scales cleanly across three intended device classes:

1. **Headless Single-Board Computers (SBCs):** Single-board computers running without a monitor (such as Raspberry Pi boards, home/edge appliances, or dedicated network nodes). Only the microkernel, required hardware drivers, storage, and serial/network services—including the minimal text shell (`badger-shell`)—are launched, omitting any display or compositor stack.
2. **Display-Board Monitors:** Dedicated monitors acting as information boards, status dashboards, or digital signage. The system boots directly into a minimal graphics/compositor pipeline presenting one or more sandboxed display applications, with optional touch, keyboard, or mouse interaction and without interactive desktop clutter.
3. **Classic PCs:** Traditional desktop and workstation PCs booting directly into the graphical Compositor and Intent-First Desktop (`badger-desktop-shell`) with full interactive display, keyboard, mouse, and touch input, multi-user realms, protected system settings, and general-purpose sandboxed applications. Classic PCs do not include a non-graphical text shell in their normal boot path (A/B root rollback in `badger-store` recovers from broken graphics updates; developer CLIs run as regular sandboxed apps when needed — see [ADR-005](DECISIONS.md#adr-005-separate-headless-cli--desktop-profiles-app-owned-intent-output--follow-ups)).

Where local interaction is present, Badger OS supports control via **keyboard, mouse, or touch** through isolated user-space input drivers routed to the trusted Compositor.

---

## 1. Hardware Independence via the Adapter Pattern

Instead of scattering `#[cfg(target_arch = "...")]` conditionals throughout kernel logic, Badger OS inverts the dependency between the kernel and the CPU architecture:

```text
+-------------------------------------------------------------------+
|                   User Space (Unprivileged / EL0)                 |
|     [ Untrusted Apps ]   [ System Services ]   [ 3rd-Party Drv ]  |
+---------------------------------+---------------------------------+
                                  |  badger-abi (1 unified IPC syscall)
+---------------------------------v---------------------------------+
|                     badger-core (Pure Rust Lib)                   |
|   Scheduler | CapTable | Memory Ownership | IPC | Quotas & DMA    |
|               (0% inline asm, 100% ISA-independent)               |
+---------------------------------+---------------------------------+
                                  |  High-level Intents & Events
+---------------------------------v---------------------------------+
|                      Architecture Adapter                         |
|  [ adapter-aarch64 ] [ adapter-riscv64 ] [ adapter-linux-sim ]    |
|     Boot, Trap Frame, Page Tables, Cache Ops, Interrupts, IOMMU   |
+-------------------------------------------------------------------+
```

### Key Rules
1. **`badger-core` is hardware-blind:** It contains no inline assembly, register names, or board-specific MMIO addresses. It receives normalized `KernelEvent` inputs (e.g., `Syscall`, `PageFault`, `Interrupt`, `TimerTick`) from the active Adapter and issues high-level **intents** (e.g., *activate protection domain*, *map frame with permissions*, *acknowledge IRQ*).
2. **Feature Negotiation & Fallbacks:** At boot, the Adapter reports a `HardwareCapabilities` profile (e.g., ASID support, IOMMU presence, hardware crypto/atomics, pointer authentication).
   * **Functional/Performance features** missing in silicon (such as missing ASIDs, software TLB refills, or missing crypto instructions) are emulated or compensated transparently by the Adapter or upper software layers.
   * **Security enforcement features** missing on a target (such as missing IOMMU or hardware pointer authentication) trigger stricter compile-time/loader policies in the upper layer rather than silent downgrade.
3. **Host Simulation (`adapter-linux-sim`):** Because `badger-core` only talks to a `Platform` trait interface, the entire microkernel can run as a standard user-space process on Linux for deterministic unit testing, fuzzing, and fast debugging.

---

## 2. Threat & Trust Model

Badger OS separates code into two strict trust domains:

| Component | Origin | Trust Level | Primary Defense Focus |
| :--- | :--- | :--- | :--- |
| **`badger-core` & `Platform` Adapters** | Built-in (OS Author) | **Trusted (TCB)** | Minimal code size, type safety, strict input validation & resource quotas at the syscall boundary. |
| **System Services, 3rd-Party Drivers & Apps** | External / User Space | **Untrusted** | Hardware MMU isolation, unforgeable `CapTable`, `1 Writer XOR N Readers` memory, DMA confinement, CPU/RAM quotas. |

* **Inside the Trusted Core:** No redundant internal runtime barriers are added between `badger-core` and its `Platform` implementation; Rust's type system prevents internal state bugs.
* **At the Syscall Boundary & Outside:** Everything arriving from user space—including third-party drivers and external network/USB data—is treated as potentially hostile.

---

## 3. Unforgeable Per-Process Capability Tables (`CapTable`)

Processes have **no ambient authority**. There are no global process IDs, raw physical addresses, or global device namespaces accessible from user space.

Every process owns a kernel-protected table:

```rust
cap_table: [Option<Capability>; MAX_CAPS]
```

User-space code only sees local slot indices (`Handle(0)`, `Handle(1)`, …). Guessing or forging an index cannot escalate privileges because any lookup resolves strictly against the caller's own `cap_table`.

### Core Capabilities
1. **`PageCap`:** Ownership of a physical memory page (`Exclusive` read/write or `Frozen` read-only).
2. **`ChannelCap`:** Permission to send or receive on a specific IPC endpoint.
3. **`MmioCap`:** Permission to map the exact MMIO register frame(s) of a single hardware peripheral.
4. **`IrqCap`:** Permission to wait for and acknowledge a single hardware interrupt line.
5. **`DmaCap`:** Permission to perform controlled DMA transfers within owned DMA pages.
6. **`TimerCap`:** Permission to read clocks or arm timers. Pure computation/decoder processes omit `TimerCap`, neutralizing timing side-channels and enabling deterministic execution.

---

## 4. Memory Model: Kernel-Enforced `1 Writer XOR N Readers`

Classic shared memory (`MAP_SHARED` writable by multiple processes) is forbidden by design, eliminating inter-process data races and TOCTOU / double-fetch vulnerabilities.

* **Hardware Enforcement, Kernel Ownership:** The CPU's MMU checks permissions on every memory access at hardware speed (zero runtime kernel overhead per load/store), while `badger-core` acts as the runtime borrow checker when mapping or transferring pages.
* **Valid Page States:**
  * **`Exclusive` (`&mut Page`):** Mapped read/write into **at most one** process at any point in time.
  * **`Frozen` (`&Page`):** Immutable; mapped read-only into **N** processes simultaneously (ideal for shared code, fonts, or broadcast buffers). Nobody can write to a frozen page.
* **Zero-Copy Transfer (`move`):** Transferring a buffer from Process A to Process B removes the `PageCap` from `A.cap_table` (`Option::take()`), unmaps it from A, inserts it into `B.cap_table`, and maps it into B.

---

## 5. Single Minimal IPC Primitive

To keep the microkernel small, auditable, and free from kernel-mode page faults during user pointer dereferencing, Badger OS avoids multi-tier cross-address-space kernel `memcpy` paths.

There is **exactly one IPC syscall mechanism**:

> **Fixed Register Payload (6 words / 48 bytes) + Optional `CapTable` Slot Transfer (`move` or `freeze`)**

* **Small messages & return values (≤ 48 bytes):** Travel directly in CPU registers with zero memory allocation and zero MMU overhead.
* **Medium & large payloads (> 48 bytes):** Placed into a reusable 4 KiB **envelope page** (or multi-page buffer) and transferred atomically via the optional `CapTable` slot parameter (`move` for exclusive handoff, `freeze` for read-only sharing). High-rate small events can be batched into a single page in user space before moving.

---

## 6. Third-Party Drivers & Safe DMA Architecture

Because third-party drivers are untrusted external code, Badger OS confines hardware access across three device classes while preserving full I/O throughput:

1. **MMIO + IRQ Peripherals (GPIO, I2C, SPI, UART):**
   Confined on *all* boards strictly via `MmioCap` and `IrqCap`. A faulty or malicious driver cannot touch other peripherals or foreign RAM.
2. **Central SoC DMA Controllers (e.g., Raspberry Pi DMA channels):**
   The driver holds a `DmaCap` + `PageCap` rather than raw DMA controller MMIO registers. Submissions (batched to amortize syscall cost) pass handles to the kernel/adapter, which verifies ownership in `cap_table` before programming physical addresses into the DMA engine.
3. **Bus-Master Devices with On-Device DMA (PCIe, NVMe, USB xHCI):**
   * **Platforms with an IOMMU / ARM SMMU:** The Adapter programs device page tables strictly from the driver's owned `PageCap` pool—providing full hardware isolation even for untrusted binary drivers.
   * **Platforms without an IOMMU:** Raw untrusted binary bus-master drivers are rejected. Bus-master drivers on IOMMU-less boards must be compiled from source with `#![forbid(unsafe_code)]` against the system's verified `badger-dma` typestate ring crate (`InFlightDma` / `DmaBuf`).

### Mandatory DMA Safety Invariants
* **DMA Quarantine on Driver Crash:** Because processes abort immediately on panic (`panic = "abort"`), a crashing driver may leave hardware actively writing via DMA. Physical pages marked as DMA-active are placed in **kernel quarantine** upon process termination and are never recycled to other processes until the Adapter resets/disables the hardware device (or hands them back to the restarted instance of the same driver).
* **Cache-Line Isolation:** All `DmaBuf` allocations enforce hardware cache-line alignment (e.g., `>= 64 bytes` / full 4 KiB pages) so non-coherent ARM DMA cache invalidations never corrupt adjacent Rust variables via false sharing.

---

## 7. Application Sandbox, Multi-User Sovereignty & Privacy Model

Badger OS extends zero ambient authority into user-space application lifecycles, storage, networking, multi-user management, and sensitive peripherals—favoring minimal, high-leverage mechanisms over complex abstractions.

### 7.1 Confined App Containers & Crash-Safe Storage
There is **no global filesystem tree** (`/` or `C:\`) and no path-based `open("/arbitrary/path")` syscall. Apps start cleanly from their immutable binary rather than persisting full RAM snapshots, avoiding heap bloat and SD/SSD wear.

```text
App Container (managed exclusively by System Storage Service)
├── bundle/   (Immutable: ELF binary, read-only assets, capability manifest)
└── data/     (Mutable: App-private state in open/standard formats)
```

* **Immutable `bundle/` & Scoped `data/`:** `bundle/` maps read-only via `Frozen` `PageCap`s; `data/` is accessed via a single container-scoped `ChannelCap` (no `..` upward traversal). Uninstalling atomically removes `bundle/` + `data/` with **zero residue**.
* **Portal File Access & Sandboxed Previews:** External files are granted individually via a trusted File Picker Portal (`PageCap` / single-file `ChannelCap`). Untrusted document/media previews render out-of-process into `Frozen` pixel pages composited safely into the host window.
* **At-Rest Encryption:** Per-user realms use symmetric encryption (`ChaCha20-Poly1305` / `AES-256-GCM` bound to passphrase or hardware TPM/key) against physical media theft.
* **Storage Core (`badger-store`):** The System Storage Service builds on a minimal log-structured, copy-on-write store. Data is written append-only as content-hashed chunks forming a Merkle tree; nothing is overwritten in place. A commit atomically flips a root pointer held in a checksummed A/B superblock pair (the only duplicated space on the medium), so no journal or `fsck` is needed and a power loss always leaves the last valid root. This single mechanism also covers boot and OS updates: a new system root is written as `pending` and becomes `confirmed` only after a successful boot, otherwise boot falls back to the last confirmed root; only chunks that changed cost extra space. Only the current and last confirmed system root are retained by default, user data keeps no history unless a root is explicitly pinned (and released again), and a fixed free-space reserve keeps commits and garbage collection possible on a full medium. A container (`bundle/` or `data/`) is one root; uninstalling drops the root and garbage collection reclaims its chunks. Each realm encrypts its chunks with its own key, so deleting a realm's key also erases its data (crypto-shredding). Flash wear is a design constraint: SD cards and SSDs must not be stressed unnecessarily, so writes are sequential and never in place, small changes are batched in RAM into group commits instead of being flushed one by one, and the root pointer is flipped only per commit. The store is hardware-blind: it sees only a `BlockDevice` trait and a superblock at a fixed offset, while how firmware finds the loader is the Platform adapter's concern. The core knows objects only as hash trees of opaque bytes; richer structure is left to user-space layers and added only when real usage demands it.

### 7.2 Multi-User Realms & Device Ownership Without `sudo`
Badger OS eliminates `root` and `sudo`—**no running process can ever escalate its own privileges**:
* **Isolated User Realms & Local Sharing:** Each logged-in user receives capabilities strictly for their own encrypted realm. Users cannot see or steal each other's data, and can selectively share specific containers locally by granting a read-only or read-write `ChannelCap`.
* **Device Owner via Trusted Path:** Even the device owner's everyday session runs unprivileged. User creation/deletion (`UserAdminCap`), storage quotas, and OS updates live exclusively in the **System Operator Console**, reachable only via a hardware-intercepted **Secure Attention Key (Trusted Path)** + Owner authentication. The Owner can delete a user's encrypted container as a whole to reclaim disk space, but cannot decrypt another user's private data.

### 7.3 Protected System Settings & Gesture-Only Clipboard
* **Tamper-Proof Settings:** Apps hold zero write authority to the System Settings Service; benign preferences (theme, locale) are read-only `Frozen` snapshots, and proposed changes require explicit user confirmation via a System Broker.
* **No Global Clipboard:** Ambient background clipboard access does not exist. Copy/paste and drag-and-drop transfer a `Frozen` `PageCap` from source to target **strictly upon a genuine hardware user gesture** in the trusted Compositor.

### 7.4 Three-Tier Network Isolation (`NetCap`)
Rather than high-maintenance per-domain firewall lists or transparent distributed IPC (`CapTP`), the user-space network service enforces three coarse, zero-maintenance `NetCap` scopes (while cross-device sharing uses explicit user-space network apps):
1. **`Offline` (Default):** No `NetCap` granted—zero network reachability for local tools, editors, and decoders.
2. **`LAN-Only`:** Restricted strictly to private local IP ranges (e.g., printers, NAS, local smart-home); cannot phone home to the internet.
3. **`Internet-Only`:** Permits public internet traffic while blocking private/loopback IP ranges, neutralizing DNS-rebinding attacks against local routers and LAN devices.

### 7.5 Brokered Sensor & Media Access (Microphone, Camera, Peripherals)
Sensitive capture devices follow a **defense-in-depth split** between hardware drivers, the System Media Broker, and applications:

```text
[ Mic / Camera HW ]
        |  MmioCap + IrqCap + DmaCap (Zero network/storage caps!)
        v
[ Isolated Driver ]  --(Exclusive/Frozen PageCap)-->  [ System Media Broker ]
                                                              |  Session ChannelCap
                                                              |  (User consent + indicator)
                                                              v
                                                      [ Authorized App ]
```

1. **Network-Blind Drivers:** Only the dedicated user-space audio/camera driver holds hardware capabilities (`MmioCap`, `IrqCap`, `DmaCap`) and **zero** network or storage `ChannelCap`s, preventing driver-level exfiltration.
2. **Ephemeral Session Capabilities & Instant Cut-Off:** Apps receive a revocable, session-scoped `ChannelCap` only after user consent via the System Media Broker, which enforces non-spoofable active-capture indicators and immediately severs access (and powers down DMA) upon mute, revocation, or window close.
3. **Zero-Copy Media Streaming:** Frames and audio buffers flow via `PageCap` ownership transfer (`move` or `freeze`) at hardware speed without writable shared memory.
