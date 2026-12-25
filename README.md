# Badger OS

A calm, private, and crash-resistant operating system designed to be simple to use and secure by default.

Instead of asking you to manage complex folder trees, permissions, or background clutter, Badger OS focuses on what you actually want to do—while keeping your files, apps, and hardware cleanly separated under the hood.

---

## Where Badger OS Runs

Badger OS adapts to three kinds of devices—controlled seamlessly with **keyboard, mouse, or touch**:

1. **Classic PCs:** Everyday desktops and laptops with a clean, distraction-free graphical workspace and separate spaces for each user.
2. **Display-Board Monitors:** Dedicated screens for dashboards, info boards, or digital signage without unnecessary desktop clutter.
3. **Headless Single-Board Computers:** Small devices like Raspberry Pi boards running quietly without a monitor (e.g., home appliances or local servers).

*Technical details:* [Target Devices & Hardware Independence](docs/ARCHITECTURE.md#target-devices) · [Architecture Adapter Model](docs/ARCHITECTURE.md#1-hardware-independence-via-the-adapter-pattern)

---

## A Calm, Intent-First Desktop

Traditional systems make you remember which app does what and where every setting is hidden. On a Classic PC, Badger OS starts with **one central bar**:

* Type what you want to do—such as *"new spreadsheet"*, *"dark mode"*, or *"pancake recipe"*—and pick from a short, instant list of suggestions.
* Local tasks, your own files, and system settings are handled **offline and locally** in milliseconds, without cloud AI or streaming your keystrokes to the internet.
* A clean single-focus workspace keeps your attention on your current task, while a quiet status rail shows background tasks at a glance.

*Technical details:* [Classic PC Desktop UI & Intent-First Shell Specification](docs/DESKTOP_UI.md)

---

## Simple Files, Tags & Crash-Safe Storage (`badger-store`)

Instead of burying documents in deep folder trees, everyday files in Badger OS are organized with simple **tags** (like `#vacation` or `#taxes`) so you can find anything instantly without making duplicate copies.

Behind the scenes, **`badger-store`** protects your data:

* **Safe against power loss:** Changes are written onto fresh space first and switched cleanly in one step, so an unexpected power outage never leaves half-written, corrupted files behind.
* **No wasted duplicate space:** Identical data is stored only once and checked automatically for disk errors.
* **Safe system updates:** Updates install alongside your working system and fall back automatically if anything goes wrong on restart.
* **Works with the outside world:** USB sticks, ZIP archives, and software projects (such as Git) get normal folder views whenever you exchange files or work on code.

*User guide:* [How Badger OS Stores Your Files (`badger-store`)](docs/user/storage.md)  
*Technical details:* [Storage Core Architecture](docs/ARCHITECTURE.md#71-confined-app-containers--crash-safe-storage) · [ADR-002: Content-Addressed Storage & Git Projections](docs/DECISIONS.md#adr-002-content-addressed-storage-with-path-tree-projections-git-compatible)

---

## Privacy, Multi-User Spaces & Clean Apps

Badger OS protects your privacy by design—without pop-up fatigue or complex security settings:

* **Contained apps & clean uninstalls:** Every app lives in its own isolated space. It cannot browse your personal files unless you explicitly pick a file to share, and removing an app leaves zero leftovers behind.
* **Private user spaces (no hidden superuser):** On a shared computer, each user has their own encrypted space. Even the device owner cannot read another user's private files.
* **Simple network boundaries:** Apps are **offline by default** and only receive local-network or internet access when needed.
* **Camera, microphone & clipboard on your terms:** Recording devices require your consent and show a clear indicator you can cut off immediately; copy and paste only happens when you actually trigger it.

*Technical details:* [Application Sandbox, Multi-User Realms & Privacy Model](docs/ARCHITECTURE.md#7-application-sandbox-multi-user-sovereignty--privacy-model) · [Capability Tables & Memory Ownership](docs/ARCHITECTURE.md#3-unforgeable-per-process-capability-tables-captable)

---

## Built for Reliability

Even hardware drivers (for graphics, storage, keyboards, and networking) run isolated from the core system. If a driver encounters a problem, it cannot corrupt your files, spy on other apps, or bring down your data.

*Technical details:* [Threat Model](docs/ARCHITECTURE.md#2-threat--trust-model) · [Isolated Drivers & Safe DMA](docs/ARCHITECTURE.md#6-third-party-drivers--safe-dma-architecture) · [Why Rust for Badger OS](docs/RUST_VS_C.md)

---

## Trying Badger OS

Badger OS is currently in active development. You can try the prototype on Linux without an emulator, run it in QEMU, or boot it from a USB stick on `x86_64` PCs.

*Technical details & setup instructions:* [Development, Setup, QEMU & USB Boot Guide](docs/DEVELOPMENT.md#running--emulating-badger-os)

---

## For Developers

All engineering specifications, architectural principles, and project plans are kept separate from user guides:

* [**Architecture Specification**](docs/ARCHITECTURE.md) — Microkernel design, capability tables, memory ownership, IPC, drivers, and security model.
* [**Principles & Derived Rules**](docs/PRINCIPLES.md) — Core architectural principles (`G1`–`G5`) and concrete rules (`R1`–`R16`).
* [**Development & Setup Guide**](docs/DEVELOPMENT.md) — Repository layout, toolchains, QEMU/Raspberry Pi emulation, USB boot, tests, and debugging.
* [**Architecture Decisions (ADR)**](docs/DECISIONS.md) — Accepted and rejected design decisions.
* [**Implementation Plans**](docs/plans/README.md) — Dependency-ordered execution plans (`01`–`05`) for open milestones.
* [**Roadmap**](docs/ROADMAP.md) & [**Backlog**](docs/BACKLOG.md) — Project milestones and long-term goals.
