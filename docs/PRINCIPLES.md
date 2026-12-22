# Badger OS – Core Principles & Derived Rules

This document captures the invariant core of **Badger OS** in a small set of concise principles and derives concrete, verifiable rules for architecture, IPC, memory, UI, storage, and code structure.

> Concrete coding guidelines for day-to-day implementation (including how to avoid generic decorator towers) live in [**AGENTS.md**](../AGENTS.md). Binding architectural decisions live in [**DECISIONS.md**](DECISIONS.md).

---

## 1. Core Principles

<a id="g1"></a>
### G1 – Zero Ambient Authority
No process holds implicit privileges, global names, or implicit trust. Every access to resources, data, or hardware requires an explicit, unforgeable capability.

<a id="g2"></a>
### G2 – Exclusive Ownership or Immutability (`1 Writer XOR N Readers`)
At any point in time, state and memory belong either exclusively to a single writer or are shared immutably across any number of readers.

<a id="g3"></a>
### G3 – Minimal, Hardware-Blind Core (*Minimal TCB*)
The privileged core stays as small as possible and completely decoupled from concrete CPU or board hardware. Drivers, system services, and applications run isolated in user space.

<a id="g4"></a>
### G4 – Clear Contracts Over Internal Leaks (*Contract Over Composition*)
Components communicate through a small set of explicit, typed contracts. Externally, only the interface matters—never the internal structure or layering behind it.

<a id="g5"></a>
### G5 – Zero Legacy Baggage & Restraint
Historical OS compatibility layers and speculative abstractions do not belong in the system. External or legacy formats are translated strictly at explicit outer boundaries.

---

## 2. Derived Rules

Every rule links back to the principle(s) from which it is derived.

### A. Security & Isolation

* **R1 – No Global Namespace, No `root`/`sudo`:** There is no global filesystem tree (`/`, `C:\`), no global URL scheme namespace, and no privileged superuser account; running processes can never escalate their own privileges. *(from [G1](#g1), [G5](#g5))*
* **R2 – Strict EL0 Isolation:** Device drivers, system services (`desktop`, `storage`, `compositor`, `network`), and applications run as unprivileged user-space processes with their own `CapTable`—not inside the kernel address space. *(from [G1](#g1), [G3](#g3))*
* **R3 – Confined Hardware & Safe DMA:** Drivers receive only `MmioCap`/`IrqCap`/`DmaCap` for their own device (zero network or storage capabilities for sensor drivers); bus-master DMA requires IOMMU isolation or `#![forbid(unsafe_code)]` against `badger-dma`, plus kernel DMA quarantine on crash. *(from [G1](#g1), [G3](#g3))*
* **R4 – No Aliased Writable Shared Memory:** `MAP_SHARED`-style memory writable by multiple processes is forbidden; cross-process sharing is strictly immutable (`Frozen`) or exclusive handoff (`Move`). *(from [G2](#g2))*

### B. IPC, Transport & Memory

* **R5 – Single Minimal IPC Transport:** Inter-process communication uses one unified kernel primitive (fixed register payload + optional `Move`/`Freeze` capability transfer) instead of a syscall or `ioctl` sprawl. *(from [G2](#g2), [G3](#g3), [G4](#g4))*
* **R6 – Asynchronous Multiplexing Over Busy-Polling:** Services wait on multiple `ChannelCap`s, `IrqCap`s, and `TimerCap`s simultaneously via a lightweight `WaitSet`/`Notification` primitive (with a kernel-supplied `Badge`) instead of busy-polling or spawning one thread per channel. *(from [G3](#g3), [G4](#g4))*
* **R7 – Scalable Transfers & Fine-Grained Delegation:** Larger data streams use multi-page buffer transfers or reusable page pools under `1 Writer XOR N Readers`; brokers delegate fine-grained access at runtime via dynamically created, immediately revocable `ChannelCap`s (`RevocationEpoch`). *(from [G1](#g1), [G2](#g2), [G4](#g4))*
* **R8 – Clear Zero-Heap Boundary:** The kernel (`badger-core`), `badger-abi`, and hardware drivers remain 100% `#![no_std]` and zero-heap; EL0 applications and large storage indexes use quota-bounded dynamic memory instead of artificial tiny compile-time array limits. *(from [G3](#g3), [G5](#g5))*
* **R9 – Lean Service Base Contract:** Every EL0 system service implements a small, uniform base protocol (typed wire messages, `Status`, orderly 2-phase `Shutdown`) without introducing a heavy generic IDL toolchain. *(from [G4](#g4), [G5](#g5))*

### C. Architecture, UI & Storage

* **R10 – Hardware Inversion via Adapters:** `badger-core` and system services contain no inline assembly and no `#[cfg(target_arch = "...")]` branches; architecture and board specifics live strictly in thin adapters behind stable traits. *(from [G3](#g3))*
* **R11 – Declarative UI by Default:** Applications publish immutable, declarative UI trees (`UiTree` in a `Frozen` page) to the trusted compositor; raw pixel surfaces (`MediaSurface`) are granted only via explicit capability. *(from [G1](#g1), [G2](#g2), [G4](#g4))*
* **R12 – Content-Addressed Storage, Paths Only at Boundaries:** Internally, `badger-store` stores immutable content-addressed chunks with atomic A/B root commits; traditional directory trees exist only as capability-scoped projections at external boundaries (Git, ZIP, FAT32). *(from [G1](#g1), [G2](#g2), [G5](#g5))*
* **R13 – Strict Device-Profile Separation:** Desktop and headless profiles stay strictly separated (`profile-desktop` vs. `profile-headless`); a Classic PC desktop never carries a bare-metal text-shell boot path. *(from [G3](#g3), [G5](#g5))*

### D. Code, Design & Verification

* **R14 – Small Immutable Objects & Narrow Contracts:** Implementations follow *Elegant Objects*—immutable value objects, code-free primary constructors, narrow polymorphic traits, and explicit composition without hidden side effects. *(from [G2](#g2), [G4](#g4))*
* **R15 – No Generic Decorator Towers:** Internal decorator chains must not leak as deeply nested generic types (`A<B<C<D<E>>>>`) into public signatures, struct fields, or across subsystem boundaries; encapsulate them via named envelopes, `&mut dyn Trait`, or EL0 IPC (see [**AGENTS.md**](../AGENTS.md)). *(from [G4](#g4), [G5](#g5))*
* **R16 – Deterministic Host Verification:** New logic is verified deterministically on the host via `Fake*` implementations and `adapter-linux-sim`, and audited with `cargo xtask policy`, rather than relying solely on manual hardware or QEMU runs. *(from [G3](#g3), [G4](#g4))*
