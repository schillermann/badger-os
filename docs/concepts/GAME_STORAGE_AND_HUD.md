# Game HUD, High-Score Name Entry & Per-Game Persistence (`badger-store`)

This concept document defines the permanent architecture for unified in-game HUDs across the TV Console and x86_64 Desktop profiles as well as crash-safe, per-game persistent storage backed by `badger-store`, in accordance with [`PRINCIPLES.md`](../PRINCIPLES.md) (`G5`, `R8`, `R12`, `R13`, `R15`).

---

## 1. Unified Game HUD (TV Mode = x86_64 Desktop Mode)

Games in Badger OS run in two device profiles:
- **TV Console Mode (`badger-console`, e.g., Raspberry Pi Zero Rev 1.3):** Renders only the active game's `MediaSurface` full-screen while preserving aspect ratio.
- **Desktop Mode (`services/desktop`, x86_64):** Embeds the exact same `MediaSurface` inside a declarative ADR-001 card (`UiTree`).

### Design Rule (`R11`)
Games separate **pure playfield pixels** (`MediaSurfaceSource::sample` / `sample_row`) from **declarative HUD & phase overlays** (`MediaSurfaceSource::game_hud() -> Option<GameHud>`). Both `badger-console` (TV) and `badger-compositor` (Desktop) render the exact same `GameHud` natively in display resolution using `GameHudLayout` + `GameHudPainter` (`SystemFont`), keeping score digits, labels, name entry, and Hall-of-Fame tables razor-sharp at every resolution without baking bitmap text into low-res game surfaces.

Using **Badger Maze** (`apps/badger-maze`) as the reference implementation:
- **Geometry:** Pure `304 × 336` px 19×21 playfield (`SURFACE_WIDTH × SURFACE_HEIGHT`) paired with a flush native top HUD strip (`24 px` at `1×`, `48 px` at `2×`, `72 px` at `3×`), giving an exact `304 × 360` 1:1 fit on `360p`, `608 × 720` 2:1 fit on `720p`, and `912 × 1080` 3:1 fit on `1080p` TVs as well as native HiDPI typography on Desktop.
- **Top HUD (bilingual `EN`/`DE`):** `SCORE`/`PUNKTE`, `HIGH SCORE` (including the top holder's name), `LVL`, and `LIVES`/`LEBEN` (mini life icons).
- **Game-Over Name Entry (`GamePhase::NameEntry`):** When a player achieves a qualifying Top-10 score (`> 0`), a centered arcade name picker opens (up to 6 uppercase ASCII characters: `A-Z`, `0-9`, `-`).
  - **Gamepad:** `D-Pad Up/Down` cycles characters, `D-Pad Left/Right` moves the cursor, `B4` deletes, `B3` confirms, `B2` cancels.
  - **Keyboard:** Direct typing, `Backspace` deletes, `Arrow` keys navigate, `Enter` confirms.
- **Hall of Fame (`GamePhase::GameOver`):** Displays the sorted Top-10 leaderboard (highlighting the newly committed entry in gold) and starts a new game on `Start` or `Enter`.

---

## 2. Per-Game Persistence via `badger-store` (`R12`, `G5`)

Game save data is **never** stored in FAT32 files, global filesystem paths, or raw unpartitioned sectors. Instead, all games persist data uniformly through Badger OS's content-addressed copy-on-write store (**`badger-store`**):
- **SHA-256 integrity** on every stored chunk
- **Atomic A/B superblock commits** (power-loss safe)
- **Automatic copy-forward garbage collection** when the append-only log reaches its free-space reserve (`StoreFault::ReserveExhausted`)
- **Hardware-blind access** through `&mut dyn ObjectStore` (`ConsoleGameStore` in `services/console/src/storage.rs` and `LocalAppHost` in `services/desktop/src/apps.rs`)

### Per-Game `RootId` Namespace (`0x0003_xxxx`)

Every game owns an isolated [`RootId`] in the `badger-store` catalog and can store arbitrary per-game state under it:

| `RootId` | Game / Domain | Payload Format |
| :--- | :--- | :--- |
| `0x0002_0001` – `0x0002_0003` | Desktop (notes, versions, user settings) | `services/desktop` |
| `0x0003_0000` | **Badger Arcade Settings** (`CONSOLE_SETTINGS_ROOT`) | `ConsoleSettings` (`12` bytes, magic `BDGRCS01`, e.g. HDMI master volume) |
| `0x0003_0001` | **Badger Maze** (`BADGER_MAZE_DATA_ROOT`) | `HighScoreTable` (`176` bytes, magic `BMHS0001`, fits in 1 Merkle leaf chunk) |
| `0x0003_0002` | **Bomber Badger** (`BOMBER_BADGER_DATA_ROOT`) | Reserved for per-game saves / statistics |
| `0x0003_0003+` | Future games | Assigned sequentially per `GameId` |

> **Profile Separation Note (`R13`):** Because `services/desktop` and `services/console` stay strictly decoupled, both profiles define the same `0x0003_xxxx` constants in sync (`services/console/src/storage.rs` and `services/desktop/src/apps.rs`).

---

## 3. Platform Integration

### Raspberry Pi Zero Rev 1.3 (SD Card)
The BCM2835 boot ROM requires an MBR-partitioned SD card with a FAT32 boot partition. Persistent game data is isolated from boot firmware via a dedicated partition:

1. **MBR Partition 1 (`0x0C` FAT32):** Raspberry Pi boot firmware (`bootcode.bin`, `start.elf`, `fixup.dat`), `kernel.img`, and `config.txt` (never written by Badger OS).
2. **MBR Partition 2 (`0xBA`, `BADGER_STORE_MBR_TYPE`):** Dedicated `badger-store` partition (e.g., 1–16 MiB).
   - `drivers/rpi/src/sd.rs` (`find_mbr_partition`) locates type `0xBA` and confines EMMC access strictly to those partition bounds via `BoundedSd`.
   - `kernel/adapters/rpi-zero/src/main.rs` mounts `badger_store::LogStore` at boot (automatically formatting a fresh `0xBA` partition with A/B superblocks on first boot).
   - If no `0xBA` partition is present, Badger Arcade degrades gracefully to in-RAM high scores without blocking boot.

### x86_64 Desktop (`services/desktop`)
- `LocalAppHost` loads and commits game save data through the signed-in user's `ObjectStore` (inside the encrypted per-user realm on partition 4).
- When a user account is deleted (`GatedDesktop` / `vault.purge_realm` in `services/desktop/src/gate.rs`), all `0x0003_xxxx` game roots are purged alongside the user's other realm roots.
