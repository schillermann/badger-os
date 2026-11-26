# Badger OS – Architecture Specification

This document defines the core architectural direction of **Badger OS**: an architecture-independent, capability-secured microkernel operating system in Rust designed to safely execute untrusted applications **and** untrusted third-party device drivers.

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
3. **Host Simulation (`adapter-linux-sim`):** Because `badger-core` only talks to an Adapter trait interface, the entire microkernel can run as a standard user-space process on Linux for deterministic unit testing, fuzzing, and fast debugging.

---

## 2. Threat & Trust Model

Badger OS separates code into two strict trust domains:

| Component | Origin | Trust Level | Primary Defense Focus |
| :--- | :--- | :--- | :--- |
| **`badger-core` & `Adapter`** | Built-in (OS Author) | **Trusted (TCB)** | Minimal code size, type safety, strict input validation & resource quotas at the syscall boundary. |
| **System Services, 3rd-Party Drivers & Apps** | External / User Space | **Untrusted** | Hardware MMU isolation, unforgeable `CapTable`, `1 Writer XOR N Readers` memory, DMA confinement, CPU/RAM quotas. |

* **Inside the Trusted Core:** No redundant internal runtime barriers are added between `badger-core` and its `Adapter`; Rust's type system prevents internal state bugs.
* **At the Syscall Boundary & Outside:** Everything arriving from user space—including third-party drivers and external network/USB data—is treated as potentially hostile.

---

## 3. Unforgeable Per-Process Capability Tables (`CapTable`)

Processes have **no ambient authority**. There are no global process IDs, raw physical addresses, or global device namespaces accessible from user space.

Every process owns a kernel-protected table:

```rust
cap_table: [Option<Capability>; MAX_CAPS]
```

User-space code only sees local slot indices (`Handle(0)`, `Handle(1)`, …). Guessing or forging an index cannot escalate privileges because any lookup resolves strictly against the caller's own `cap_table`.

### The Five Core Capabilities
1. **`PageCap`:** Ownership of a physical memory page (`Exclusive` read/write or `Frozen` read-only).
2. **`ChannelCap`:** Permission to send or receive on a specific IPC endpoint.
3. **`MmioCap`:** Permission to map the exact MMIO register frame(s) of a single hardware peripheral.
4. **`IrqCap`:** Permission to wait for and acknowledge a single hardware interrupt line.
5. **`DmaCap`:** Permission to perform controlled DMA transfers within owned DMA pages.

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
