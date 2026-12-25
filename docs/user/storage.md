# How Badger OS Stores Your Files (`badger-store`)

Badger OS stores your files, apps, and system updates in **`badger-store`**—a storage system built around a simple goal: **your data should stay easy to find, safe from power loss, and private by default.**

You do not need to know any technical details to use Badger OS. This guide explains the core idea behind `badger-store` and roughly how it works in everyday terms.

---

## 1. The Core Idea: Tags Instead of Deep Folders

Most operating systems ask you to manage nested folder trees like:

```text
Documents / 2026 / Vacation / Receipts / hotel_final_v2.pdf
```

That creates everyday headaches:
* What if a file belongs in two places (both *Vacation* and *Taxes*)? You either pick one and forget where you put it, or make a duplicate copy.
* Finding a file means remembering *where* you saved it instead of *what* it is.

In Badger OS, everyday items—notes, documents, spreadsheets, photos—are organized with simple **tags** like `#vacation` or `#taxes`:
* One file can carry several tags without being copied.
* You find anything immediately by typing a word or `#tag` into the central search bar, or by opening the **Files & Tags** library.
* Your tags stay attached to the file even as you edit and save new versions of it.

---

## 2. How `badger-store` Works (The Simple Version)

### Never overwrite what already works
Think of a traditional hard drive like a paper notebook where saving a file means erasing an old page and writing over it. If the power goes out halfway through, the page is half-erased and damaged.

`badger-store` works differently:

```text
1. Write changes onto fresh, unused space     (your old version stays untouched)
2. Check that everything arrived intact
3. Flip one "current" bookmark to the new version
```

* **Safe during power loss or crashes:** If the battery dies or the power fails mid-save, the bookmark still points to the last complete, healthy version. There are no half-written files and no slow disk-repair screens after a crash.
* **Gentle on SSDs and SD cards:** Small changes are grouped together and written cleanly in sequence instead of wearing out the same spots over and over.
* **Built-in safety reserve:** A small slice of free space is always kept in reserve so saving and automatic cleanup still work even when your disk is nearly full.

### Digital fingerprints prevent duplicates and silent errors
Whenever Badger OS saves a piece of data, it computes a unique **digital fingerprint** from its contents:
* **No wasted space on duplicates:** If two files—or two versions of the same document—share identical parts, `badger-store` stores those shared parts **only once**.
* **Automatic integrity checks:** When Badger OS reads data back, it checks the fingerprint. If a storage chip ever degrades or flips a bit, the system detects it immediately instead of silently feeding you corrupted data.
* **Previous versions without bloating your disk:** Keeping an earlier snapshot of a document or project only needs space for the parts that actually changed.

### Safe system updates with automatic fallback
The same bookmark mechanism protects Badger OS itself:
1. A system update is written cleanly alongside your currently working system.
2. When you restart, Badger OS tries the new version.
3. Only after the new version starts up cleanly does it become the confirmed default. If anything goes wrong, Badger OS automatically falls back to the last working version.

---

## 3. Privacy, Apps, and Clean Uninstalls

* **Separate, encrypted spaces per user:** On a shared computer, each user's files are encrypted with their own key. Other users—even the device owner—cannot read your private files. Removing a user's key makes their data unreadable right away.
* **Apps stay in their own lane:** Every app gets its own private storage area and cannot silently browse your personal documents. When an app needs one of your files, you choose that file explicitly.
* **Zero leftovers when uninstalling:** Because each app lives in its own self-contained space, uninstalling an app cleanly removes both the program and its data—no leftover configuration folders or hidden clutter.

---

## 4. Working With USB Sticks, ZIP Files, and Projects

Even though Badger OS uses tags for everyday files, the outside world still expects traditional folders—USB sticks, ZIP downloads, email attachments, and software projects (such as Git repositories).

Badger OS handles this **at the boundary**:
* **USB sticks & ZIP archives:** When you import from or export to a USB drive or ZIP file, Badger OS translates cleanly between standard folders and your library.
* **Software & Git projects:** Developer projects provide a normal folder view (such as `src/main.rs` and `Cargo.toml`) scoped strictly to that single project, so tools like Git work naturally without opening up the rest of your computer.

---

## Want the Technical Details?

If you are a developer or curious about the engineering behind `badger-store` (Merkle trees, A/B superblocks, copy-on-write logging, encryption envelopes, and path-tree projections):

* [Architecture Specification – Section 7.1: Confined App Containers & Crash-Safe Storage](../ARCHITECTURE.md#71-confined-app-containers--crash-safe-storage)
* [ADR-002: Content-Addressed Storage with Path-Tree Projections (Git-Compatible)](../DECISIONS.md#adr-002-content-addressed-storage-with-path-tree-projections-git-compatible)
* [Principles & Derived Rules – R12 (Content-Addressed Storage)](../PRINCIPLES.md#c-architecture-ui--storage)
* [Storage Scale & Daily-Driver Apps Plan](../plans/04_STORAGE_SCALE_AND_APPS.md)
