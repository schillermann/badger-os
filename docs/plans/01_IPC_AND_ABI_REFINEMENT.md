# Plan 01 – IPC & ABI Refinement

**Goal:** Complete Badger OS's inter-process communication and service-contract foundation *before* migrating the desktop, apps, and drivers into isolated EL0 processes—incorporating proven microkernel lessons from seL4, Fuchsia/Zircon, Plan 9, and Redox OS without compromising zero ambient authority or minimal TCB complexity.

**Dependencies:** None (this is the foundational milestone for Plans `02`–`05`).

**Governing Principles & Rules:** [G1](../PRINCIPLES.md#g1), [G2](../PRINCIPLES.md#g2), [G3](../PRINCIPLES.md#g3), [G4](../PRINCIPLES.md#g4), [G5](../PRINCIPLES.md#g5) — `R5`, `R6`, `R7`, `R9`, `R14`, `R15`, `R16`.

---

## 1. Asynchronous Event Multiplexing (`WaitSet` + `Badge`) — `R6`
*(Lesson from seL4 `Notification`/`Badge`, Fuchsia `zx_port`, and Redox `event:`)*

- [ ] **Design & ADR:** Add a binding ADR in `docs/DECISIONS.md` specifying the minimal `WaitSetCap` / `Notification` multiplexing contract (zero-heap, bounded registrations per wait set, kernel-assigned `Badge(u64)`).
- [ ] **`badger-core` WaitSet implementation:**
  - [ ] Add `WaitSetCap` (or bound notification object) to `kernel/core/src/captable.rs` and `kernel/core/src/ipc.rs`.
  - [ ] Allow binding `ChannelCap` (readiness), `IrqCap` (interrupt pending), and `TimerCap` (deadline expired) entries to a `WaitSet` with caller-chosen `Badge(u64)` tags.
  - [ ] Support blocking `Wait` and non-blocking `TryWait` delivering the ready `Badge` bitmap/event without waking unrelated threads or busy-polling.
- [ ] **`badger-abi` safe wrappers:**
  - [ ] Add typed `WaitSetHandle`, `WaitBadge`, and `WaitEvent` value objects in `abi/src/`.
  - [ ] Provide deterministic `FakeWaitSet` for host unit tests.
- [ ] **Verification:** Deterministic `adapter-linux-sim` test showing a single-threaded EL0 service sleeping on 2 `ChannelCap`s + 1 `IrqCap` + 1 `TimerCap` and waking with exact `Badge` dispatch.

## 2. Dynamic `ChannelCap` Creation, Delegation & Instant Revocation — `R7`
*(Lesson from Plan 9 per-resource servers & capability brokers)*

- [ ] **Runtime channel minting:** Allow EL0 brokers (e.g., Storage Service, File Picker Portal, Media Broker) to mint bounded `ChannelCap` pairs at runtime within their process quota instead of relying exclusively on static `init` wiring.
- [ ] **`ChannelCap` transfer via `CapTransfer`:** Extend `kernel/core/src/ipc.rs` and `abi/src/wire.rs` so `CapTransfer::Move` cleanly transfers `ChannelCap`s (with optional rights attenuation, e.g., read-only or send-only) in addition to `PageCap`s.
- [ ] **Instant revocation (`RevocationEpoch`):** Verify that revoking a delegated `ChannelCap` immediately fails subsequent sender/receiver calls with `IpcStatus::EndpointClosed` and wakes any blocked peer or `WaitSet` without crashing the peer process.
- [ ] **Verification:** End-to-end `adapter-linux-sim` test simulating a broker minting a scoped `ChannelCap`, transferring it over an existing IPC channel, exchanging messages, revoking it, and verifying clean `EndpointClosed` wake-up.

## 3. Multi-Page Buffer Transfers & Reusable Page Pools — `R7`
*(Lesson from Fuchsia `Vmo` & multicore TLB-shootdown awareness)*

- [ ] **Multi-page ownership object (`BufferCap` / `PageRange`):**
  - [ ] Extend `kernel/core/src/ownership.rs` and `captable.rs` so contiguous or bounded multi-page regions (`N × 4 KiB`) can be transferred atomically under `1 Writer XOR N Readers` (`Move` or `Freeze`) in a single IPC call.
  - [ ] Enforce per-process `RamQuota` accounting on transfer and clean rollback on `TransferRejected`.
- [ ] **Streaming page-pool convention:** Extend `abi/src/envelope.rs` (`EnvelopePool` / ping-pong buffer lease pattern) so high-throughput streams (storage blocks, large text documents, audio/video frames, network packets) reuse owned buffers instead of per-message allocate/map churn.
- [ ] **Verification:** Host tests in `badger-core` and `badger-abi` covering multi-page `Move`, multi-reader `Freeze`, quota rejection, and zero-leak page scrubbing on release.

## 4. Lean Typed Wire Convention in `badger-abi` — `R5`, `R9`, `G5`
*(Lesson from Fuchsia FIDL without introducing a heavy IDL compiler)*

- [ ] **Uniform RPC message framing:** Define a tiny, versioned, zero-heap message header convention in `abi/src/` (`protocol_id`, `version`, `opcode`, `flags`, `status`) that fits cleanly into both 6-word register calls (`WireFrame`) and `EnvelopePage` / multi-page payloads.
- [ ] **Typed encode/decode helpers:** Provide small, `#![forbid(unsafe_code)]`, fail-fast cursor/codec primitives in `badger-abi` so services do not hand-roll incompatible `[u64; 6]` bit-packing layouts.
- [ ] **Reference migration:** Migrate at least one existing IPC pair (`apps/ipc-server` + `apps/ipc-client`) to the unified typed wire convention as the canonical template.

## 5. Service Base Contract, `AdminChannelCap` Introspection & Interposition — `R9`, `G4`
*(Lesson from Plan 9 & Redox OS composability and live debuggability—without ambient authority)*

- [ ] **Standard `AdminChannelCap` base protocol:** Define a minimal uniform control contract every EL0 system service implements on a dedicated, capability-gated control endpoint:
  - [ ] `Ping` (liveness check)
  - [ ] `Status` (service state, active tasks/clients, version)
  - [ ] `Metrics` (bounded fixed counters: messages handled, errors, memory quota used)
  - [ ] `SessionClosing` / `Shutdown` (cooperative Phase-1 flush hook with bounded deadline for 2-phase teardown)
- [ ] **Transparent EL0 IPC Interposition proof:** Build and test a minimal transparent proxy/audit interceptor in `adapter-linux-sim` sitting between an EL0 client and an EL0 server via `ChannelCap`, demonstrating that logging, rate-limiting, or fault-injection can be composed across process boundaries without client or server awareness.
- [ ] **Documentation sync:** Update `docs/ARCHITECTURE.md` (Section 5: IPC Primitive) to reflect `WaitSet`, multi-page transfers, dynamic `ChannelCap` delegation, and the `AdminChannelCap` base contract.

---

## Definition of Done

- [ ] `cargo xtask policy` passes cleanly.
- [ ] `cargo test` passes across the entire workspace, including new `adapter-linux-sim` multi-process IPC tests.
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` passes cleanly.
- [ ] No generic decorator towers introduced (`AGENTS.md` / `R15`).
