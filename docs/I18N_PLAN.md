# Langfristiger Architektur- & Umsetzungsplan: Mehrsprachigkeit (i18n) in Badger OS

> **Ziel:** Echte, kollisionsfreie Mehrsprachigkeit für Badger OS und Drittanbieter-Apps — `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap, im strengen *Elegant Objects*-Stil und ohne historische Altlasten.

---

## 1. Leitprinzipien (Keine Altlasten)

1. **Keine Sprachkollisionen im Suchraum:**
   - Zu jedem Zeitpunkt ist genau **ein** Sprachpaket pro Kontext aktiv.
   - Gemischte DE+EN-Keyword-Strings (wie `"undo rueckgaengig revert"`) werden vollständig abgelöst — keine False Friends (`brief`, `hell`, `die`, `bald`/`bold`), halber Suchraum, präziseres Ranking, sauberer Web-Fallback.
2. **Offenes ABI für Dritt-Entwickler (Open/Closed):**
   - Kein geschlossenes `enum Locale { EnUs, DeDe }` im OS-ABI oder quer durch alle Crates.
   - Stattdessen ein offenes BCP-47 Value Object `LanguageTag` (`FixedStr<8>`, z. B. `"en"`, `"de"`, `"de-DE"`, `"fr"`), sodass Dritt-Apps beliebige Sprachen mitliefern können, ohne das OS-ABI jemals zu ändern.
3. **OS-Standard-Verben (`StandardVerb`) statt 100× „Rückgängig“:**
   - Universelle Aktionen (`Undo`, `Redo`, `Copy`, `Cut`, `Paste`, `Bold`, `ZoomIn`, `LineStart`, `NextDiagnostic`, …) werden als semantische OS-Verben definiert.
   - Apps binden Standard-Aktionen an `StandardVerb` → Label, Suchvokabular und Konsistenz liefert das OS automatisch in der Nutzersprache. Eigene Übersetzungen liefern Apps nur für echte App-Spezialbefehle.
4. **Deterministische Fallback-Kette pro App:**
   - Auflösung: `exakter Tag ("de-DE")` → `Sprachbasis ("de")` → `App-Default (z. B. "en")`.
   - Jede App bleibt immer bedienbar und in der Intent Search auffindbar, aber innerhalb einer App ist immer genau **ein** Sprachpaket aktiv.
5. **Sprach-agnostischer Kern:**
   - `badger-compositor`, `badger-intent`-Matching und `desktop.rs` enthalten **kein** `match locale`. Die Sprachauswahl geschieht an genau einer Grenze (Settings → `LanguagePack` / `FrozenSettingsSnapshot`).

---

## 2. Ziel-Architektur

```mermaid
flowchart TD
    Settings["System Settings / FrozenSettingsSnapshot"] -->|"LanguageTag (BCP-47)"| Pack["LanguagePack (OS-Sprachpaket)"]
    Settings -->|"LanguageTag (read-only)"| AppHost["AppHost / EL0-IPC"]

    Pack -->|"Seeds + Stoppwörter + Normalizer"| Intent["badger-intent (IntentLookup-Stack)"]
    Pack -->|"UI-Strings (Chrome, Popups, Hints)"| Compositor["badger-compositor"]
    Pack -->|"UsQwertyKeymap / DeQwertzKeymap"| Input["drivers/virtio-input"]

    AppHost -->|"StandardVerb + App-eigene Sprachpakete (Fallback)"| Intent
    AppHost -->|"Lokalisierter UiTree + ShortcutSheet"| Compositor
    Vault["ProfileVault (UserIntentProfile)"] -->|"Gelernte Synonyme pro LanguageTag"| Intent
```

---

## 3. Kern-Verträge & Value Objects (Elegant Objects)

### 3.1 `LanguageTag` (`services/privacy` bzw. `abi`)
- **Typ:** Unveränderliches Value Object mit `FixedStr<8>` (ASCII, normalisiert auf Kleinbuchstaben/BCP-47).
- **Konstanten:** `LanguageTag::EN` (`"en"`), `LanguageTag::DE` (`"de"`), `LanguageTag::EN_US` (`"en-US"`), `LanguageTag::DE_DE` (`"de-DE"`).
- **Verhalten (Tell, Don't Ask):**
  - `base_language(&self) -> &str` (`"de-DE"` → `"de"`)
  - `matches(&self, other: &LanguageTag) -> bool` (exakter Match)
  - `matches_base(&self, other: &LanguageTag) -> bool` (Sprachbasis-Match)
- **Ablösung:** Ersetzt das geschlossene `Locale`-Enum in `services/privacy/src/settings.rs` (oder `Locale` wird ein dünner Typ-Alias / Wrapper um `LanguageTag`).

### 3.2 `StandardVerb` (`services/intent`)
- **Typ:** Kleines, stabiles Enum für universelle Desktop-/Editor-Aktionen (`Undo`, `Redo`, `Copy`, `Cut`, `Paste`, `Bold`, `Italic`, `Heading`, `List`, `ZoomIn`, `ZoomOut`, `LineStart`, `LineEnd`, `DocStart`, `DocEnd`, `PrevWord`, `NextWord`, `MoveLineUp`, `MoveLineDown`, `NextDiagnostic`, `ToggleMode`).
- **Nutzen:** Eine App übergibt in `AppCommandSpec` entweder `CommandText::Verb(StandardVerb::Undo)` oder `CommandText::Custom { label, keywords }` (für App-Spezialbefehle).

### 3.3 `LanguagePack` (`services/intent` / `services/compositor`)
- **Vertrag (`trait` oder unveränderlicher Katalog):**
  - `tag(&self) -> LanguageTag`
  - `intent_seeds(&self) -> &'static [SeedEntry]` (sprachreine Built-in-Intent-Seeds)
  - `stopwords(&self) -> &'static [&'static str]` (sprachreine Stoppwörter — z. B. `"die"` nur in DE, `"the"` nur in EN)
  - `fold_umlauts(&self) -> bool` (Umlaut-Folding nur dort, wo sprachlich sinnvoll)
  - `verb_text(&self, verb: StandardVerb) -> (&'static str, &'static str)` (`(label, keywords)`)
- **Fakes:** `FakeLanguagePack` für isolierte Unit-Tests ohne echte Sprachdateien.

### 3.4 Dritt-App-Vertrag (`IntentManifest` + `AppHost`)
- **Statisch im Manifest (`services/loader`):**
  - Lokalisierte App-Einträge `LocalizedManifestEntry { tag: LanguageTag, label, keywords }` + `default_language: LanguageTag`.
  - Resolver wählt beim Laden über die Fallback-Kette genau **einen** Eintrag passend zum aktiven `LanguageTag`.
- **Zur Laufzeit (`services/compositor/src/app.rs`):**
  - `AppHost::set_language(&mut self, tag: LanguageTag)` (bzw. Übergabe bei `spawn`) teilt Apps die aktive Sprache mit.
  - Apps publizieren `UiTree`, `ShortcutSheet` und `AppCommandSpec` direkt in der gewählten Sprache (oder ihrem Fallback).

---

## 4. Phasenplan (inkrementell & jederzeit fortsetzbar)

### Phase 1 — ABI- & Privacy-Fundament (`LanguageTag`)
- [x] `LanguageTag` Value Object (`FixedStr<8>`, BCP-47-Validierung, `base_language()`, `resolve_fallback()`) einführen.
- [x] `Locale` in `services/privacy/src/settings.rs` auf `LanguageTag` umstellen (inkl. `FrozenSettingsSnapshot`).
- [x] Unit-Tests für exakten Match, Sprachbasis-Match (`de-DE` → `de`) und Default-Fallback (`fr` → `en`).

### Phase 2 — Sprachreines `badger-intent` (`StandardVerb` & `LanguagePack`)
- [x] `StandardVerb` in `services/intent/src/resolver.rs` definieren.
- [x] Gemischte DE+EN-Seed-Liste in `services/intent/src/lib.rs` in getrennte `EN_SEEDS` und `DE_SEEDS` (plus getrennte Stoppwortlisten `EN_STOPWORDS` / `DE_STOPWORDS`) aufteilen.
- [x] `Intents::for_language(pack)` einführen; `Intents::new()` nutzt `EN` als deterministischen Default.
- [x] `AppCommandSpec` um `StandardVerb`-Support erweitern, sodass Standard-Befehle automatisch aus dem aktiven `LanguagePack` benannt und gesucht werden.
- [x] `UserIntentProfile` (`services/intent/src/profile_store.rs`) pro `LanguageTag` partitionieren, damit gelernte Synonyme nach einem Sprachwechsel keine fremde Sprache vergiften.
- [x] Kollisions-Regressionstests schreiben (`"brief history"` in EN darf nicht `NoteCreate` triggern; `"bald"` in DE darf nicht `Bold` triggern).

### Phase 3 — `badger-text`, `badger-compositor` & `DeQwertzKeymap`
- [x] `apps/text/src/commands.rs`: `EditorCommands` auf `StandardVerb` umstellen (alle gemischten `"undo rueckgaengig"`-Strings entfernen).
- [x] `apps/text/src/mode.rs`: `EditorHints` und `ShortcutSheet` sprachrein über `LanguageTag` / `LanguagePack` liefern.
- [x] `services/compositor/src/scene/nav.rs` & `layer/overlay.rs`: UI-Texte für Command-Bar, Power-Modal, Shortcut-Popup und Status-Pill über ein kleines `DesktopStrings`-Value-Object (gespeist vom `LanguagePack`) beziehen.
- [x] `drivers/virtio-input/src/lib.rs`: `DeQwertzKeymap` (inkl. `ä ö ü ß`, `y`/`z`, `AltGr`-Ebene) als eigene `Keymap`-Implementierung ergänzen (schließt auch den offenen Punkt in `DESKTOP_AUDIT_CHECKLIST.md`).
- [x] `services/compositor/src/font.rs`: Bei Bedarf `Latin1GlyphMap`-Dekorator für westeuropäische Akzente (`é`, `è`, `ç`, `ñ`) ergänzen.

### Phase 4 — Live-Sprachwechsel im Desktop (`kernel/adapters/aarch64/src/desktop.rs`)
- [x] `SettingsItem::Language` als 3. Option neben `Theme` und `TextSize` in `SettingsState` und `AccessibilitySettingsUi` ergänzen.
- [x] Bei Sprachwechsel live umschalten:
  - `DesktopIntentEngine` auf das neue `LanguagePack` umstellen + `StickyIntentLookup::invalidate()`,
  - `AppHost::set_language(tag)` an alle laufenden Apps propagieren,
  - aktive Tastatur-`Keymap` (`UsQwertyKeymap` ↔ `DeQwertzKeymap`) umschalten.
- [x] Integrationstest: Sprachwechsel `EN → DE → EN` prüft Live-Update von Settings-UI, Intent-Proposals, Shortcut-Popup und Keymap ohne Neustart.

### Phase 5 — Langfristige Erweiterungen (erst wenn Dritt-Apps & Spellcheck da sind)
- [ ] **Lokalisierte `IntentManifest`s (`services/loader`):** Mehrere Sprachpakete pro App-Manifest mit Fallback-Kette.
- [ ] **Community-CAS-Sprachpakete (`badger-storage`):** Reine Daten-Overlays `TranslationPack { target_app_hash: ContentHash, language: LanguageTag, entries }` mit 0 Capabilities — neue Sprachen für beliebige Apps ohne Neukompilierung.
- [ ] **Sprache pro Task / Dokument:** Optionales `Task::language: Option<LanguageTag>` (z. B. linke Split-Karte `DE` mit DE-QWERTZ, rechte Split-Karte `EN` mit US-QWERTY — automatischer Fokus-Wechsel ohne Kollision).

---

## 5. Verifikationskriterien pro Phase

Jede Phase gilt erst als abgeschlossen, wenn:
1. `cargo fmt --check` und `cargo clippy --all-targets -- -D warnings` fehlerfrei sind.
2. `cargo xtask policy` (`#![forbid(unsafe_code)]`, `#![no_std]`, `badger-dma`) grün ist.
3. Alle Unit-Tests (inkl. neuer isolierter EO-Tests mit `FakeLanguagePack` / `FakeIntentLookup`) und `cargo xtask build` (`adapter-aarch64`) grün sind.
4. Kein `match locale` außerhalb der zentralen Sprachpaket-Auswahl existiert.

---

## 6. Explizite Nicht-Ziele (Leitplanken)

- **Kein externes i18n-Framework / keine Heap-Allokationen** (`gettext`, `fluent`, `HashMap<String, String>` sind in `#![no_std]`/zero-heap ausgeschlossen).
- **Kein simultaner Mischbetrieb mehrerer Sprachen** im selben Token-Pool.
- **Kein Übersetzen technischer Identifier** (Protokoll-Felder, CAS-Hashes, `ContentHash`, interne Action-IDs bleiben immer sprachneutral).
