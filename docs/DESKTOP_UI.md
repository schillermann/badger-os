# Badger OS – Classic PC Desktop UI & Intent-First Shell Concept

This document defines the user experience, interaction model, and architectural concepts for the **Classic PC** desktop interface of **Badger OS**.

> See [**ARCHITECTURE.md**](ARCHITECTURE.md) for the underlying microkernel, capability, compositor, and storage security model.

---

## 1. Design Philosophy

Traditional desktop operating systems force users to think in terms of **applications, file hierarchies, and settings panels** (*"Which program opens spreadsheets? Where is it installed? Where did I save that file?"*). Badger OS inverts this model for Classic PCs:

1. **Beginner-First & Intuitive:** Zero technical jargon, minimal visual chrome, clear visual hierarchy, and self-evident controls. New users should succeed on their first try without reading a manual.
2. **Intent-First, Not App-First:** Users express *what they want to accomplish* (e.g., *"create a new spreadsheet"*, *"pancake recipe"*, *"make screen brighter"*) rather than choosing which application to launch. Applications are implementation details behind capabilities and intents.
3. **100% Keyboard-Operable:** Every action—launching tasks, switching contexts, managing windows, adjusting settings, and browsing results—can be performed completely via keyboard using a tiny, consistent set of keys (`Super`, `↑`/`↓`, `Tab`, `Enter`, `Esc`) with discoverable on-screen hints. Mouse and touch remain first-class, seamless input methods alongside the keyboard.
4. **Minimal Design, Focus on Usability:** A calm, uncluttered interface that keeps attention on the current task and reveals secondary options only when needed (progressive disclosure).
5. **Local, Fast & Private by Default:** Intent recognition runs locally with sub-10 ms latency, requires no cloud account, and never leaks local queries or personal usage patterns off the device.

---

## 2. The Central Intent Surface (Search & Action Bar)

The centerpiece of the PC desktop is a **single, central input field**—always visible on the home surface and summonable from anywhere with a single keystroke (e.g., `Super` / `Meta`).

```text
+-------------------------------------------------------------------+
|  What would you like to do?                                       |
|  > create a new spreadsheet                                       |
+-------------------------------------------------------------------+
|  [Enter]  Create new spreadsheet               (Local Action)     |
|  [ ↓   ]  Open recent: Household Budget        (Your Document)    |
|  [ ↓   ]  Search web for "create a new..."     (Web Search)       |
+-------------------------------------------------------------------+
```

### Unified Entry Point
The user never has to decide in advance whether they are searching locally, running a command, or searching the internet:

* **Task & Creation Intents:** Typing *"create a new spreadsheet"* or *"write a letter"* resolves directly to the matching local action and opens a fresh workspace—without requiring the user to know the app's name.
* **User Content Lookup:** Typing part of a document name or topic surfaces matching items from the user's own encrypted realm.
* **System Actions:** Typing *"increase volume"*, *"connect Wi-Fi"*, or *"dark mode"* routes to the protected System Settings Broker.
* **Web Search Fallback:** Typing *"pancake recipe"* or *"weather tomorrow"* recognizes that no local task matches with high confidence and presents internet search results directly.

### Live Type-Ahead & Error Recovery
As the user types, the Intent Surface updates a short list of **2 to 4 ranked suggestions** in real time:
* `Enter` executes the top-ranked suggestion immediately.
* `↑` / `↓` selects an alternative suggestion (including always keeping *Search the web* one keystroke away).
* `Esc` clears or dismisses the Intent Surface and returns focus to the active task.

This live ranking makes occasional misclassifications painless: if the top guess is wrong, the user presses `↓` and `Enter`—and that correction automatically teaches the system for next time.

### Output, Follow-Up Inputs & Focus Preservation
The Central Intent Surface is strictly a **stateless, trusted launcher and dispatcher**—not a chat transcript or monolithic command console (see [ADR-005](DECISIONS.md#adr-005-separate-headless-cli--desktop-profiles-app-owned-intent-output--follow-ups)):
* **App-Owned Output & Follow-Up Prompts:** Whenever an executed intent produces readable output or requires follow-up input (e.g., calculation results, Wi-Fi password, search results, settings form, or build logs), it opens or focuses the **dedicated, least-privilege target app** as a workspace task. Because apps render declarative [`UiTree`](DECISIONS.md#adr-001-hybrid-ui-model--declarative-ui-trees-by-default-capability-gated-mediasurface)s in a single 4 KiB page, this is lightweight, visually uniform, and keeps app-specific state and credentials out of the trusted Intent Surface. Background tasks that need user input later signal **`PendingInput`** in the right-side Status Rail.
* **Focus-Preserving One-Shot System Actions:** Trivial system actions that require no follow-up input (e.g., adjusting volume, changing brightness, toggling dark mode) execute without stealing focus from the currently active task, surfacing only a brief, non-intrusive confirmation.
* **No Catch-All "Intent Output App":** Routing all outputs into a single shared output app is explicitly avoided, as it would accumulate ambient capabilities across domains and weaken Badger OS's zero-trust model.
* **No Bare-Metal Text Shell on Classic PCs:** Classic PCs boot directly into the graphical Compositor and Intent-First Desktop; `badger-shell` belongs exclusively to the Headless SBC and serial bring-up profile. If developers need interactive CLI workflows (such as `git` or `cargo` alongside [ADR-002](DECISIONS.md#adr-002-content-addressed-storage-with-path-tree-projections-git-compatible)), they run inside a regular sandboxed desktop app rather than as a non-graphical desktop boot mode.

---

## 3. LLM-Free Probabilistic Intent Resolution

A core design goal is that the Central Intent Surface works **entirely without a Large Language Model (LLM)**—staying fast, deterministic, auditable, low-memory, and runnable even on modest hardware.

Instead of generative AI, intent resolution uses a lightweight **probabilistic & statistical NLP pipeline**:

```text
User Query
   │
   ▼
1. Normalization & Typo Tolerance
   (lowercase, tokenization, stop-word filtering, fuzzy / n-gram matching)
   │
   ▼
2. Probabilistic Scoring  ──►  P(Intent | Tokens)
   - Seed model (Multinomial Naive Bayes / TF-IDF linear scorer)
   - Lightweight synonym / static word-vector lookup (optional)
   - Per-user learned weights (Frecency + Bayesian selection counts)
   │
   ▼
3. Parameter / Slot Extraction (rule-based)
   (optional inline arguments: titles, numbers, times, simple math)
   │
   ▼
4. Confidence Thresholding & Ranking
   - If max P(Intent | Query) >= θ  ──► Local Intent is #1, Web Search is fallback
   - If max P(Intent | Query) <  θ  ──► Web Search is #1, low-confidence local hits below
```

### 3.1 Solving the Cold-Start Problem
Pure user data alone cannot classify queries on Day 1. Beginners need the interface to feel smart immediately:
* **Curated Seed Dataset:** Every system intent and app-declared intent ships with a compact, localized seed set of keywords, synonyms, and example phrases (e.g., 20–50 short phrases per intent).
* **Prior Probabilities:** The seed dataset initializes the baseline token probabilities so common requests (*"new table"*, *"new spreadsheet"*, *"write text"*) work out of the box before any personal history exists.

### 3.2 Continuous Learning from User Data (Online Feedback Loop)
Every time a user types a query and selects a result (either confirming `#1` or arrowing down to `#2`):
* **Bayesian Count Update:** The tokens in the query increment the learned association counts for the selected intent inside the user's private profile.
* **Frecency Weighting:** Recently and frequently chosen intents receive a bounded boost so the system adapts to the user's personal vocabulary and habits (e.g., if a user consistently writes *"budget"* to mean *"create a new spreadsheet"*).
* **Decay & Bounds:** Learned weights decay gently over time and are bounded so old habits never permanently override clear new queries.

### 3.3 Typo Tolerance & Vocabulary Gap Mitigation
* **Fuzzy Matching & Character n-Grams:** Beginners frequently make spelling mistakes (*"spredsheet"*, *"tabele"*). Combining word tokens with character 3-grams and edit-distance matching keeps recall high without heavy models.
* **Compact Synonym Tables / Static Embeddings:** To handle paraphrases that do not share exact words (e.g., *"calculate monthly expenses"* → `spreadsheet.create`), the classifier can optionally incorporate a small static synonym map or compact word vectors (a few megabytes, zero neural inference runtime).

### 3.4 Confidence Threshold & Web Search Fallback
When the user types *"pancake recipe"*:
* None of the registered local intents exceed the confidence threshold $\theta$.
* The ranker promotes **`web.search`** to the top slot (`Enter`), displaying internet results via the isolated web search handler while keeping any weak local matches unobtrusively below.

### 3.5 Explicit Scope Boundaries
Without an LLM, the engine intentionally focuses on **single-step intents with optional simple parameters** (e.g., *"new spreadsheet"*, *"timer 10 minutes"*, *"pancake recipe"*). Complex multi-step natural-language chaining (e.g., *"find yesterday's PDF, extract the numbers into a spreadsheet, and email it to Alex"*) is explicitly out of scope for the probabilistic classifier.

---

## 4. Integration with Badger OS Architecture & Security

The Intent-First Desktop fits directly into Badger OS's zero-trust, capability-based architecture:

### 4.1 Declarative App Intent Manifests
Applications do not hardcode themselves into menus or intercept global input. Instead, each app's immutable `bundle/` manifest declares the **intents** it can fulfill:
* Example: a spreadsheet app declares `spreadsheet.create` and `spreadsheet.open`, along with localized display labels and seed phrases.
* If multiple apps can handle an intent, the user can seamlessly pick a preferred handler without ever managing file extensions or MIME tables manually.

### 4.2 Least-Privilege Execution via Intent Broker
When the user confirms an intent (e.g., `spreadsheet.create`):
1. The **Trusted Intent Shell** asks the **Intent Broker / Init Service** to launch or focus the registered handler.
2. The Broker grants **only** the minimal capabilities required for that task (e.g., a newly allocated document `ChannelCap` inside the user's realm)—never ambient filesystem or network access.

### 4.3 Privacy-Preserving Personalization & Network Isolation
* **Encrypted Local Learning:** All user query statistics and learned Bayesian weights are stored exclusively in the logged-in user's encrypted `badger-store` realm. Deleting a user realm crypto-shreds their entire behavioral model.
* **Strict `Offline` vs. `Internet-Only` Split:**
  * The Intent Classifier itself runs completely **`Offline`** (zero `NetCap`).
  * Local keystrokes are **never** streamed to external search engines while typing by default.
  * Only when the user explicitly selects/executes a **Web Search** action is the query handed over via IPC to an isolated **`Internet-Only`** search/browser service (which has zero access to local user documents or LAN devices).

### 4.4 Trusted Compositor Input
The Central Intent Surface is rendered and controlled by the **trusted Compositor / Shell**, ensuring that untrusted applications cannot spoof the search bar, steal focus, or sniff keystrokes typed into the Intent Surface.

---

## 5. Workspace Layout & Live Task Status Rail

Instead of a traditional overlapping window manager with manual resizing and scattered tabs, Badger OS uses a **Single-Focus workspace** paired with a **right-side Live Task Status Rail**.

```text
+--------------------------------------------------+----------------------+
|                                                  |  TASKS               |
|                                                  |                      |
|               Active Focused Task                |  ● Build Project     |
|        (Full focus, zero window chrome)          |    In Progress (3/5) |
|                                                  |                      |
|                                                  |  ✓ Backup Photos     |
|                                                  |    Done              |
|                                                  |                      |
|                                                  |  ! Sync Server       |
|                                                  |    Error             |
|                                                  |                      |
|                                                  |  ◐ Export Report     |
|                                                  |    Pending input     |
+--------------------------------------------------+----------------------+
```

### 5.1 Single-Focus Default + Fullscreen + Optional 2-Slot Split
* **Single-Focus by Default:** Exactly **one** active task occupies the main workspace so the user's attention stays centered on what they are currently doing.
* **1-Key Edge-to-Edge Fullscreen:** For content-dense apps that need maximum screen real estate (such as large spreadsheets, documents, or media/web views), a single shortcut (`F11` / `Alt+F`, or the card's Fullscreen button) expands the active task edge-to-edge across the entire display and automatically hides desktop chrome and the right-side rail. Pressing `Esc`, `Alt+F`, or `F11` returns immediately to Single-Focus and restores the previous rail state.
* **1-Key 2-Slot Split (Maximum 2 Tasks):** For the rarer cases where side-by-side visibility genuinely reduces cognitive load—such as comparing two documents, checking an error log while editing, or following a recipe while writing a shopping list—a single keyboard shortcut toggles a clean **50/50 side-by-side split** with a second task. Pressing the toggle again returns immediately to Single-Focus.
* **No Overlapping Windows:** Free-floating windows, manual drag-resizing, and complex multi-pane tiling trees are intentionally omitted to keep the mental model effortless for both beginners and keyboard-driven power users.

### 5.2 Right-Side Live Task Status Rail
All other open background tasks appear in a calm, narrow **status rail docked on the right edge** of the screen:
* **Why on the Right:** In left-to-right interfaces, the left edge is the primary reading anchor, while the right edge is the natural home for live metadata, inspectors, and status indicators. Placing the rail on the right preserves widescreen vertical space, keeps the main workspace's left margin rock-solid (no horizontal layout shift when toggling the rail), and allows peripheral status glances without interrupting reading flow.
* **Auto-Compact / Collapsible:** The rail can be collapsed on demand or compacted to minimal status badges when the 2-Slot Split is active to maximize workspace width.

### 5.3 Structured Task Status Protocol
In classic operating systems, background windows are opaque—the desktop cannot tell whether a terminal tab is still computing, finished, blocked on user input, or failed.

In Badger OS, applications already communicate with the trusted Shell/Compositor over explicit IPC channels. Each running task can report its live state using a lightweight, standardized **register-sized IPC status message** (zero heap/page allocation):

| State | Meaning | Example Indicator |
| :--- | :--- | :--- |
| `Idle` | Open and ready, no active background work | Neutral dot |
| `InProgress { done, total }` | Actively working, optionally reporting completed vs. total subtasks | Progress count (`3/5`) or bar |
| `PendingInput` | Paused and waiting for a user decision or confirmation | Attention badge |
| `Done` | Background task completed cleanly | Checkmark |
| `Error` | Encountered a failure requiring attention | Error badge |

Because this status is structured and OS-native:
* Users immediately see what is running, how many tasks remain, and what needs attention—without switching windows to check.
* Keyboard shortcuts can cycle through all tasks or jump directly to the next `Error` or `PendingInput` task.
* Untrusted apps can only update **their own** status slot via their assigned session `ChannelCap`; they cannot read or spoof another task's status.

---

## 6. Keyboard-First & Left-Hand `WASD` Interaction Model

Badger OS is designed so users can operate the entire desktop and every application **without chorded finger acrobatics**, keeping left-hand navigation (`W A S D`) natural alongside a right-hand mouse, while standard arrow keys (`↑ ↓ ← →`) always work in parallel for beginners.

### 6.1 Two-Layer Shortcut Architecture (System Grammar vs. App Zone)
To prevent muscle-memory collisions (*negative transfer*) when switching between different applications while still giving each app room for its own specialized workflows, keyboard controls are strictly separated into two layers:

1. **Layer 1 — Reserved System & Navigation Grammar (100% Uniform Across the OS):**
   * Owned and enforced by the trusted **Compositor** so basic movement and orientation feel identical in every app.
   * Covers: 2D navigation (`W A S D` → `↑ ← ↓ →`), Navigation Mode toggling (`CapsLock`), switching desktop regions (`Status ↔ Search ↔ App ↔ Active Tasks`), direct task switching (`1`–`9`), and universal actions (`Enter`, `Esc`, Undo/Copy/Paste).
   * **Integrity Rule for `W A S D`:** The four navigation keys always stay together as an unbroken spatial cross without modifiers. Left/right movement is **never** split onto `Q`/`E` or gated behind a modifier.
   * **Clean Separation of Region Switching:** Switching between desktop regions (`Status ↔ Search ↔ App ↔ Active Tasks`) uses **`Alt + A` / `Alt + D`** everywhere (including inside text editors and spreadsheets), keeping bare `A` and `D` unconditionally free for left/right navigation.
2. **Layer 2 — App-Specific Shortcut Zone (Per-App Domain Actions):**
   * Because applications fulfill fundamentally different tasks (e.g., text editing, image manipulation, spreadsheets, audio), every app receives its own dedicated shortcut space for domain-specific actions—either via unreserved keys in Navigation Mode or a uniform app Leader-Key / contextual action menu.
   * Apps **cannot** override or fragment the reserved Layer 1 navigation grammar.
   * *Deferred Scope:* Concrete app-level shortcut layouts and app-internal interaction schemes are intentionally left open for now and will be fleshed out when dedicated applications are developed.

### 6.2 One-Shot Command Mode (No Chords Required)
* Outside text inputs, tapping **`Space`** (or **`1× CapsLock`** on native Badger OS) enters a brief, visually clear **Command / Navigation Mode**:
  * **`Alt + A` / `Alt + D`**: Switch desktop regions (`Status ↔ Search ↔ App ↔ Active Tasks`) cleanly without colliding with bare `W A S D`.
  * **`1`–`9`**: Jump directly to open task `#1`–`#9` (numbers appear directly on the right-side Status Rail cards).
  * **`W` / `A` / `S` / `D`** (or `↑` / `←` / `↓` / `→`) + **`Enter`**: Navigate inside the active app, editor, search suggestions, or right-side Status Rail.
  * **`Space`**: Open/focus the Central Intent Surface.
  * **`F`**: Toggle edge-to-edge **Fullscreen** (`Esc` exits back to Single-Focus).
  * **`T`**: Toggle 50/50 **2-Slot Split** (*Teilen*).
  * **`E`**: Jump directly to the next **`Error`** or **`PendingInput`** task.
  * **`R`**: Cycle the right-side Status Rail (`Expanded` / `Compact` / `Hidden`).
  * **`Q`**: Close the focused or selected task.
* After a single desktop action key is pressed, Command Mode **automatically returns to normal input**—eliminating Vim-style mode errors.

### 6.3 OS-Wide `WASD` Navigation (`1× CapsLock` Toggle)
To keep navigation **100% uniform across every text editor, spreadsheet, search bar, and list** without apps needing custom modes, the trusted **Compositor** translates `W A S D` into standard navigation events (`↑ ← ↓ →`) whenever Navigation Mode is toggled on via **`1× CapsLock`**:
* **Left hand:** `W` = `↑`, `A` = `←`, `S` = `↓`, `D` = `→` (right hand can stay comfortably on the mouse).
* Pressing **`CapsLock`** again (or `Esc`) returns immediately to normal typing (future ergonomics refinement may also support hold-to-navigate quasi-mode on `CapsLock` or alternative layouts like home-row `ESDF` / two-handed `IJKL`).
* Standard arrow keys (`↑ ↓ ← →`), `Tab`/`Shift+Tab`, `Enter`, and `Esc` always work in parallel alongside mouse and touch.
* **Discoverable Hints:** Keycap hints (e.g., `[Enter]`, `[Esc]`, `[Space]`) appear subtly next to primary actions so beginners learn keyboard navigation naturally without memorizing shortcuts.
