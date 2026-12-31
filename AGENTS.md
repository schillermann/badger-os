# Badger OS – Agent & Coding Guidelines

Binding architectural principles and derived rules live in [`docs/PRINCIPLES.md`](docs/PRINCIPLES.md) and [`docs/DECISIONS.md`](docs/DECISIONS.md); active dependency-ordered execution plans live in [`docs/plans/README.md`](docs/plans/README.md). Follow them on every change.

---

## 1. Core Coding Style (Elegant Objects in `#![no_std]` Rust)

- **Pure `#![no_std]` & `#![forbid(unsafe_code)]`** in `badger-core`, `libs/*` (`badger-abi`, `badger-dma`, `badger-store`, `badger-compositor`), `system/*`, `profiles/*`, and safe drivers. Isolate any required `unsafe` strictly inside thin hardware/FFI adapter bridges.
- **Zero-Heap Boundary (`R8`):** Kernel, ABI, and drivers are strictly zero-heap. Do not force artificial tiny compile-time arrays onto EL0 apps or large storage indexes; use quota-bounded dynamic memory in EL0 where scalability requires it.
- **Immutable value objects & code-free primary constructors:** Validate at boundaries, avoid two-phase initialization (`empty()` + `hydrate()`) and hidden setters.
- **Small polymorphic traits & deterministic fakes:** Keep contracts narrow (typically `<= 5` methods), test every subsystem deterministically via `Fake*` implementations and `adapter-linux-sim`.
- **No legacy baggage (`G5`):** Do not reintroduce `CapsLock`, global filesystem paths, ambient authority, or prototype/self-test leaks into live runtime paths.

---

## 2. Avoiding Generic Decorator Towers (`R15`)

In *Elegant Objects*, decorator composition disappears behind an interface—never inside an exploding type name. In `#![no_std]` Rust, deeply nested generic types like `A<B<C<D<E<F>>>>>` cause four concrete problems: **broken encapsulation** (internal layering leaks into public signatures), **stack overflows** (every layer lives inline in the same struct/frame), **monomorphization bloat**, and unreadable compiler errors.

Strictly follow these five rules:

### 1. Cap Generic Depth at `<= 2–3` Layers (Crate-Internal Only)
- Shallow generic decorators (`Audited<Bounded<T>>`) are fine inside a crate or in unit tests (zero-cost, inlineable).
- The moment a type exceeds **3 generic decorator layers** or appears in public struct fields or function signatures: **stop and apply one of the encapsulations below.**

### 2. Encapsulate Recurring Chains in Named **Envelopes**
When 2–3 decorators represent a cohesive domain stack, hide them behind a dedicated named wrapper type implementing the same trait (pattern: `SafeGate<G>` in `libs/abi/src/gate.rs`):

```rust
// ❌ Bad: decorator tower leaks into callers and signatures
pub struct Service<G> {
    gate: CountedGate<SealedGate<ValidatedGate<RetriedGate<G>>>>,
}

// ✅ Good: named envelope hides the standard chain
pub struct SafeGate<G> {
    inner: SealedGate<ValidatedGate<G>>,
}
```

### 3. Decouple In-Process Subsystem Boundaries with `&mut dyn Trait` (100% `#![no_std]`, Zero-Heap!)
- Dynamic dispatch in Rust does **not** require a heap (`Box<dyn Trait>`)!
- Assemble concrete decorators flat at the **composition root** (on the stack, in a fixed slot, or in EL0 memory) and pass only **`&dyn Trait` / `&mut dyn Trait`** across subsystem boundaries (pattern: `StoreLedger<'a>(&mut dyn ObjectStore)`).
- **Important:** Keep boundary traits **dyn-compatible (object-safe)**—no generic methods on the trait, and no `-> Self` without `where Self: Sized`.

```rust
// ❌ Bad: giant monomorphized Desktop type drags every storage decorator along
pub struct Desktop<S: ObjectStore, C: Clock, I: InputSource> { ... }

// ✅ Good: composition root owns concrete layers; subsystem only sees contracts
pub struct Desktop<'a> {
    store: &'a mut dyn ObjectStore,
    clock: &'a dyn MonotonicClock,
    input: &'a mut dyn InputSource,
}
```

### 4. Compose Across Service Boundaries via **EL0 IPC (`ChannelCap`)** Instead of In-Process Generics
- The cleanest boundary in Badger OS is an isolated EL0 process behind a `ChannelCap`.
- A client sees only the typed IPC contract—zero generics, separate stack, true hardware isolation.

### 5. Keep Hot Stack Boundaries Light
- Do not return large `no_std` values (`UiTree`, catalogs, storage blocks) by value through multi-layer decorator call chains; prefer writing into a caller-supplied `&mut` output buffer or directly into a 4 KiB `PageBuffer`/`Frozen` page.

---

## 3. Fast Subsystem Navigation Map

Jump straight to the owning module before scanning the workspace:

- **x86_64 Desktop Display / Cursor / Event Loop:** `kernel/adapters/x86_64/src/desktop.rs` + `kernel/adapters/x86_64-hal/src/gop.rs` (`GopFramebuffer`, `DoubleBufferedFramebuffer`, `BgrSwizzledFramebuffer`)
- **x86_64 Boot / ACPI / IDT / Syscalls:** `boot/limine-x86_64/`, `boot/uefi-x86_64/`, `kernel/adapters/x86_64/src/{lib.rs,trap.rs,syscall.rs}`, `kernel/adapters/x86_64-hal/src/{acpi.rs,apic.rs,limine.rs,uefi.rs}`
- **PS/2 Keyboard & Touchpad (i8042):** `drivers/ps2/src/{lib.rs,controller.rs,keyboard.rs,mouse.rs}`
- **AHCI SATA & Storage:** `drivers/ahci/`, `libs/store/`, `system/storage/`
- **AArch64 Desktop / VirtIO-GPU / Input:** `kernel/adapters/aarch64/src/desktop.rs`, `drivers/virtio-gpu/`, `drivers/virtio-input/`
- **Desktop Session / Focus / Intent / Apps:** `profiles/desktop/src/{gate.rs,session.rs,intent.rs,apps.rs}`, `system/intent/`, `system/workspace/`
- **Arcade TV Console (Pi Zero):** `profiles/arcade/src/{screen/,session.rs,catalog.rs,layout.rs,storage.rs}`
- **Graphics Rendering Layers & Surfaces:** `libs/graphics/src/{surface.rs,font.rs,theme.rs,layer/,scene/}`
- **Host Integration Tests (`adapter-linux-sim`):** `kernel/adapters/linux-sim/src/platform/tests/{core_ipc.rs,drivers_dma.rs,storage_services.rs,desktop_ui.rs,x86_64.rs}`
- **Build & Policy Automation:** `xtask/src/{cli.rs,cargo.rs,policy.rs,qemu.rs,test_runner.rs}`
- **Real-Hardware Debugging Playbook (A/B, bisection, wire-exact refactors):** `docs/hardware/DEBUGGING_PLAYBOOK.md`

---

## 4. Verification Checklist Before Finishing Code Changes

- **Fast incremental test loop (recommended during iteration):** `cargo xtask test-changed` *(runs only host crates affected by current `git` changes + transitive reverse-dependencies, using `cargo-nextest` failure-only output if installed or quiet `cargo test -q` otherwise)*
- **Full host verification gate (required before finishing):** `cargo xtask verify-host` *(runs `cargo fmt --check`, `cargo xtask policy`, full host tests with compact failure-only output, and host + `adapter-x86_64` `cargo clippy -D warnings`)*
- **Full cross-target lint (when bare-metal targets are installed):** `cargo xtask lint`
- **Limine x86_64 ELF64 / USB ISO build:** `cargo xtask build-limine-x86_64 --release` / `cargo xtask usb-image --release`
