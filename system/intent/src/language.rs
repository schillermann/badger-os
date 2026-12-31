//! Language-pure [`LanguagePack`] contracts, composable tokenization decorators
//! ([`AsciiTokens`], [`UmlautFoldedTokens`], [`StopwordFilteredTokens`]), concrete OS packs
//! ([`EnglishPack`], [`GermanPack`], [`SystemLanguagePack`]), [`FallbackLanguagePack`] decorator,
//! and deterministic [`FakeLanguagePack`] for isolated unit tests.
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap in Elegant Objects style.

use badger_abi::{DefaultLocalized, LanguageEntry, LanguageTag};

use crate::resolver::{QuickAction, StandardVerb};
use crate::{IntentKind, TokenBuf, TokenList};

/// Maximum UTF-8 bytes folded on stack inside [`UmlautFoldedTokens`].
const MAX_FOLDED_QUERY_BYTES: usize = 256;

/// Immutable seed entry pairing a language-pure keyword with its target [`IntentKind`] and weight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SeedEntry {
    intent: IntentKind,
    word: &'static str,
    weight: u32,
}

impl SeedEntry {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(intent: IntentKind, word: &'static str, weight: u32) -> Self {
        Self {
            intent,
            word,
            weight,
        }
    }

    /// Target built-in [`IntentKind`].
    #[must_use]
    pub const fn intent(self) -> IntentKind {
        self.intent
    }

    /// Language-pure normalized seed keyword.
    #[must_use]
    pub const fn word(self) -> &'static str {
        self.word
    }

    /// Evidence weight contributed on exact match.
    #[must_use]
    pub const fn weight(self) -> u32 {
        self.weight
    }
}

/// Immutable localized `(label, keywords)` pair for a [`StandardVerb`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VerbText {
    label: &'static str,
    keywords: &'static str,
}

impl VerbText {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(label: &'static str, keywords: &'static str) -> Self {
        Self { label, keywords }
    }

    /// Human-readable command label displayed in Intent Search.
    #[must_use]
    pub const fn label(self) -> &'static str {
        self.label
    }

    /// Language-pure search vocabulary matched alongside `label`.
    #[must_use]
    pub const fn keywords(self) -> &'static str {
        self.keywords
    }

    /// Returns `true` when this entry carries no display label (triggering fallback lookup).
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.label.is_empty()
    }
}

/// Immutable language-pure vocabulary for one one-shot [`QuickAction`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuickActionVocab {
    label: &'static str,
    confirmation: &'static str,
    seeds: &'static [&'static str],
    phrases: &'static [(&'static str, &'static str)],
}

impl QuickActionVocab {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        label: &'static str,
        confirmation: &'static str,
        seeds: &'static [&'static str],
        phrases: &'static [(&'static str, &'static str)],
    ) -> Self {
        Self {
            label,
            confirmation,
            seeds,
            phrases,
        }
    }

    /// Human-readable action label shown in Intent Search.
    #[must_use]
    pub const fn label(self) -> &'static str {
        self.label
    }

    /// Brief non-intrusive confirmation shown without stealing focus.
    #[must_use]
    pub const fn confirmation(self) -> &'static str {
        self.confirmation
    }

    /// Language-pure single-token seed vocabulary.
    #[must_use]
    pub const fn seeds(self) -> &'static [&'static str] {
        self.seeds
    }

    /// Language-pure two-token phrase pairs.
    #[must_use]
    pub const fn phrases(self) -> &'static [(&'static str, &'static str)] {
        self.phrases
    }
}

/// Immutable localized prefixes for OS-wide tag and title metadata proposals (5 cohesive fields).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MetadataPrefixes {
    tag_add: &'static str,
    tag_remove: &'static str,
    tag_replace: &'static str,
    rename: &'static str,
    rename_command: &'static str,
}

impl MetadataPrefixes {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        tag_add: &'static str,
        tag_remove: &'static str,
        tag_replace: &'static str,
        rename: &'static str,
        rename_command: &'static str,
    ) -> Self {
        Self {
            tag_add,
            tag_remove,
            tag_replace,
            rename,
            rename_command,
        }
    }

    /// English default metadata prefixes.
    #[must_use]
    pub const fn english() -> Self {
        Self::new("Add tag", "Remove tag", "Change tag", "Rename", "title")
    }

    /// German metadata prefixes.
    #[must_use]
    pub const fn german() -> Self {
        Self::new(
            "Tag hinzufügen",
            "Tag entfernen",
            "Tag ändern",
            "Umbenennen",
            "titel",
        )
    }

    /// Prefix for attaching a content tag (e.g. `"Add tag"` / `"Tag hinzufügen"`).
    #[must_use]
    pub const fn tag_add(self) -> &'static str {
        self.tag_add
    }

    /// Prefix for detaching a content tag (e.g. `"Remove tag"` / `"Tag entfernen"`).
    #[must_use]
    pub const fn tag_remove(self) -> &'static str {
        self.tag_remove
    }

    /// Prefix for replacing an existing tag (e.g. `"Change tag"` / `"Tag ändern"`).
    #[must_use]
    pub const fn tag_replace(self) -> &'static str {
        self.tag_replace
    }

    /// Prefix for renaming a content object (e.g. `"Rename"` / `"Umbenennen"`).
    #[must_use]
    pub const fn rename(self) -> &'static str {
        self.rename
    }

    /// Localized command prefix prefilled into Intent Search when renaming (e.g. `"title"` / `"titel"`).
    #[must_use]
    pub const fn rename_command(self) -> &'static str {
        self.rename_command
    }
}

/// Immutable localized parameter placeholders for parameterized Intent commands (5 cohesive
/// fields).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommandPlaceholders {
    rename: &'static str,
    tag: &'static str,
    search: &'static str,
    web: &'static str,
    calc: &'static str,
}

impl CommandPlaceholders {
    /// Code-free primary constructor for all parameterized Intent commands.
    #[must_use]
    pub const fn from_parts(
        rename: &'static str,
        tag: &'static str,
        search: &'static str,
        web: &'static str,
        calc: &'static str,
    ) -> Self {
        Self {
            rename,
            tag,
            search,
            web,
            calc,
        }
    }

    /// Secondary constructor specifying rename & tag placeholders with English defaults for
    /// global commands.
    #[must_use]
    pub const fn new(rename: &'static str, tag: &'static str) -> Self {
        Self::from_parts(rename, tag, "Text in files", "Search the web", "Expression")
    }

    /// English default command parameter placeholders.
    #[must_use]
    pub const fn english() -> Self {
        Self::from_parts(
            "New title",
            "Tag name",
            "Text in files",
            "Search the web",
            "Expression",
        )
    }

    /// German command parameter placeholders.
    #[must_use]
    pub const fn german() -> Self {
        Self::from_parts(
            "Neuer Titel",
            "Tag-Name",
            "Text in Dateien",
            "Im Web suchen",
            "Rechnung",
        )
    }

    /// Placeholder shown after a rename command while no title has been typed yet.
    #[must_use]
    pub const fn rename(self) -> &'static str {
        self.rename
    }

    /// Placeholder shown after a tag command while no tag name has been typed yet.
    #[must_use]
    pub const fn tag(self) -> &'static str {
        self.tag
    }

    /// Placeholder shown after a full-text file search command while no query has been typed yet.
    #[must_use]
    pub const fn search(self) -> &'static str {
        self.search
    }

    /// Placeholder shown after a web search command while no query has been typed yet.
    #[must_use]
    pub const fn web(self) -> &'static str {
        self.web
    }

    /// Placeholder shown after a calculator command while no expression has been typed yet.
    #[must_use]
    pub const fn calc(self) -> &'static str {
        self.calc
    }
}

/// Immutable per-language command alias vocabulary paired with universal English defaults.
///
/// English commands (`web`, `search`, `calc`, `tag`, `title`/`rename`) are always recognized in
/// every language; language-specific aliases (e.g. German `suche`, `rechner`, `titel`,
/// `umbenennen`) are active strictly when that [`LanguagePack`] is selected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommandVocabulary {
    rename_aliases: &'static [&'static str],
    tag_aliases: &'static [&'static str],
    search_aliases: &'static [&'static str],
    web_aliases: &'static [&'static str],
    calc_aliases: &'static [&'static str],
}

impl CommandVocabulary {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        rename_aliases: &'static [&'static str],
        tag_aliases: &'static [&'static str],
        search_aliases: &'static [&'static str],
        web_aliases: &'static [&'static str],
        calc_aliases: &'static [&'static str],
    ) -> Self {
        Self {
            rename_aliases,
            tag_aliases,
            search_aliases,
            web_aliases,
            calc_aliases,
        }
    }

    /// English default vocabulary (universal English commands only, zero foreign-language aliases).
    #[must_use]
    pub const fn english() -> Self {
        Self::new(&[], &[], &[], &[], &[])
    }

    /// German alias vocabulary (`titel`/`umbenennen`, `suche`, `rechner`) layered on top of the
    /// universal English defaults.
    #[must_use]
    pub const fn german() -> Self {
        Self::new(&["titel", "umbenennen"], &[], &["suche"], &[], &["rechner"])
    }

    /// Active-language aliases for `kind` (empty when only English defaults apply).
    #[must_use]
    pub const fn aliases(self, kind: crate::PromptCommandKind) -> &'static [&'static str] {
        match kind {
            crate::PromptCommandKind::Rename => self.rename_aliases,
            crate::PromptCommandKind::Tag => self.tag_aliases,
            crate::PromptCommandKind::Search => self.search_aliases,
            crate::PromptCommandKind::Web => self.web_aliases,
            crate::PromptCommandKind::Calc => self.calc_aliases,
        }
    }

    /// Returns `true` when `token` matches either the universal English default command or an
    /// active-language alias for `kind` (ASCII case-insensitive).
    #[must_use]
    pub fn matches(self, kind: crate::PromptCommandKind, token: &str) -> bool {
        kind.default_tokens()
            .iter()
            .chain(self.aliases(kind).iter())
            .any(|candidate| token.eq_ignore_ascii_case(candidate))
    }

    /// Canonical command token displayed in self-teaching proposals for this language (prefers the
    /// primary localized alias when present, otherwise falls back to the English default).
    #[must_use]
    pub const fn display_token(self, kind: crate::PromptCommandKind) -> &'static str {
        let aliases = self.aliases(kind);
        if aliases.is_empty() {
            kind.default_token()
        } else {
            aliases[0]
        }
    }
}

/// Immutable localized action prefixes used when formatting proposal rows (5 cohesive fields).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProposalPrefixes {
    switch_to: &'static str,
    launch: &'static str,
    open: &'static str,
    metadata: MetadataPrefixes,
    placeholders: CommandPlaceholders,
}

impl ProposalPrefixes {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn from_all(
        switch_to: &'static str,
        launch: &'static str,
        open: &'static str,
        metadata: MetadataPrefixes,
        placeholders: CommandPlaceholders,
    ) -> Self {
        Self {
            switch_to,
            launch,
            open,
            metadata,
            placeholders,
        }
    }

    /// Secondary constructor using English default command parameter placeholders.
    #[must_use]
    pub const fn from_parts(
        switch_to: &'static str,
        launch: &'static str,
        open: &'static str,
        metadata: MetadataPrefixes,
    ) -> Self {
        Self::from_all(
            switch_to,
            launch,
            open,
            metadata,
            CommandPlaceholders::english(),
        )
    }

    /// Secondary constructor using English default metadata prefixes and command placeholders.
    #[must_use]
    pub const fn new(switch_to: &'static str, launch: &'static str, open: &'static str) -> Self {
        Self::from_all(
            switch_to,
            launch,
            open,
            MetadataPrefixes::english(),
            CommandPlaceholders::english(),
        )
    }

    /// Returns a new immutable [`ProposalPrefixes`] carrying `metadata`.
    #[must_use]
    pub const fn with_metadata(self, metadata: MetadataPrefixes) -> Self {
        Self::from_all(
            self.switch_to,
            self.launch,
            self.open,
            metadata,
            self.placeholders,
        )
    }

    /// Returns a new immutable [`ProposalPrefixes`] carrying `placeholders`.
    #[must_use]
    pub const fn with_placeholders(self, placeholders: CommandPlaceholders) -> Self {
        Self::from_all(
            self.switch_to,
            self.launch,
            self.open,
            self.metadata,
            placeholders,
        )
    }

    /// Returns a new immutable [`ProposalPrefixes`] with localized tag prefixes.
    #[must_use]
    pub const fn with_tag_prefixes(self, tag_add: &'static str, tag_remove: &'static str) -> Self {
        Self::from_all(
            self.switch_to,
            self.launch,
            self.open,
            MetadataPrefixes::new(
                tag_add,
                tag_remove,
                self.metadata.tag_replace,
                self.metadata.rename,
                self.metadata.rename_command,
            ),
            self.placeholders,
        )
    }

    /// Prefix for `ResolvedAction::SwitchTask` (e.g. `"Switch to"` / `"Wechseln zu"`).
    #[must_use]
    pub const fn switch_to(self) -> &'static str {
        self.switch_to
    }

    /// Prefix for `ResolvedAction::LaunchApp` (e.g. `"Launch"` / `"Starten"`).
    #[must_use]
    pub const fn launch(self) -> &'static str {
        self.launch
    }

    /// Prefix for `ResolvedAction::OpenContent` (e.g. `"Open"` / `"Öffnen"`).
    #[must_use]
    pub const fn open(self) -> &'static str {
        self.open
    }

    /// Prefix for attaching a content tag (e.g. `"Add tag"` / `"Tag hinzufügen"`).
    #[must_use]
    pub const fn tag_add(self) -> &'static str {
        self.metadata.tag_add()
    }

    /// Prefix for detaching a content tag (e.g. `"Remove tag"` / `"Tag entfernen"`).
    #[must_use]
    pub const fn tag_remove(self) -> &'static str {
        self.metadata.tag_remove()
    }

    /// Prefix for replacing an existing content tag (e.g. `"Change tag"` / `"Tag ändern"`).
    #[must_use]
    pub const fn tag_replace(self) -> &'static str {
        self.metadata.tag_replace()
    }

    /// Prefix for renaming a content object (e.g. `"Rename"` / `"Umbenennen"`).
    #[must_use]
    pub const fn rename(self) -> &'static str {
        self.metadata.rename()
    }

    /// Localized command prefix prefilled into Intent Search when renaming (e.g. `"title"` / `"titel"`).
    #[must_use]
    pub const fn rename_command(self) -> &'static str {
        self.metadata.rename_command()
    }

    /// Localized parameter placeholder shown after a rename command (`"New title"` / `"Neuer Titel"`).
    #[must_use]
    pub const fn rename_placeholder(self) -> &'static str {
        self.placeholders.rename()
    }

    /// Localized parameter placeholder shown after a tag command (`"Tag name"` / `"Tag-Name"`).
    #[must_use]
    pub const fn tag_placeholder(self) -> &'static str {
        self.placeholders.tag()
    }

    /// Localized parameter placeholder shown after a file search command.
    #[must_use]
    pub const fn search_placeholder(self) -> &'static str {
        self.placeholders.search()
    }

    /// Localized parameter placeholder shown after a web search command.
    #[must_use]
    pub const fn web_placeholder(self) -> &'static str {
        self.placeholders.web()
    }

    /// Localized parameter placeholder shown after a calculator command.
    #[must_use]
    pub const fn calc_placeholder(self) -> &'static str {
        self.placeholders.calc()
    }
}

/// Minimal 1-method polymorphic contract splitting a free-text query into normalized tokens.
pub trait QueryTokens {
    /// Tokenizes `query` into a bounded zero-heap [`TokenList`].
    fn tokens(&self, query: &str) -> TokenList;
}

/// Base [`QueryTokens`] splitting ASCII alphanumeric runs into lowercase tokens with zero folding
/// and zero stopword filtering (compose with [`UmlautFoldedTokens`] and [`StopwordFilteredTokens`]).
#[derive(Clone, Copy, Debug, Default)]
pub struct AsciiTokens;

impl AsciiTokens {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl QueryTokens for AsciiTokens {
    fn tokens(&self, query: &str) -> TokenList {
        let mut list = TokenList::empty();
        let mut current = TokenBuf::empty();

        for ch in query.chars() {
            match ch {
                'a'..='z' | '0'..='9' => current.push_byte(ch as u8),
                'A'..='Z' => current.push_byte((ch as u8).to_ascii_lowercase()),
                _ => {
                    if current.len > 0 {
                        list.push(current);
                        current = TokenBuf::empty();
                    }
                }
            }
        }
        if current.len > 0 {
            list.push(current);
        }
        list
    }
}

/// [`QueryTokens`] decorator folding German umlauts and sharp-s (`ä/ö/ü/ß` → `ae/oe/ue/ss`)
/// before delegating to `origin`.
#[derive(Clone, Copy, Debug)]
pub struct UmlautFoldedTokens<T> {
    origin: T,
}

impl<T> UmlautFoldedTokens<T> {
    /// Code-free primary constructor wrapping `origin`.
    #[must_use]
    pub const fn new(origin: T) -> Self {
        Self { origin }
    }
}

impl<T: QueryTokens> QueryTokens for UmlautFoldedTokens<T> {
    fn tokens(&self, query: &str) -> TokenList {
        let mut folded = [0u8; MAX_FOLDED_QUERY_BYTES];
        let mut len = 0usize;
        for ch in query.chars() {
            let replacement: &[u8] = match ch {
                'ä' | 'Ä' => b"ae",
                'ö' | 'Ö' => b"oe",
                'ü' | 'Ü' => b"ue",
                'ß' => b"ss",
                _ => {
                    let mut tmp = [0u8; 4];
                    let bytes = ch.encode_utf8(&mut tmp).as_bytes();
                    if len + bytes.len() <= folded.len() {
                        folded[len..len + bytes.len()].copy_from_slice(bytes);
                        len += bytes.len();
                    }
                    continue;
                }
            };
            if len + replacement.len() <= folded.len() {
                folded[len..len + replacement.len()].copy_from_slice(replacement);
                len += replacement.len();
            }
        }
        let text = core::str::from_utf8(&folded[..len]).unwrap_or("");
        self.origin.tokens(text)
    }
}

/// [`QueryTokens`] decorator filtering language-specific stopwords from `origin`'s token stream.
#[derive(Clone, Copy, Debug)]
pub struct StopwordFilteredTokens<T> {
    origin: T,
    stopwords: &'static [&'static str],
}

impl<T> StopwordFilteredTokens<T> {
    /// Code-free primary constructor wrapping `origin` with `stopwords`.
    #[must_use]
    pub const fn new(origin: T, stopwords: &'static [&'static str]) -> Self {
        Self { origin, stopwords }
    }
}

impl<T: QueryTokens> QueryTokens for StopwordFilteredTokens<T> {
    fn tokens(&self, query: &str) -> TokenList {
        let raw = self.origin.tokens(query);
        let mut filtered = TokenList::empty();
        for tok in raw.raw_items() {
            if !self.stopwords.contains(&tok.as_str()) {
                filtered.push(tok);
            }
        }
        filtered
    }
}

/// Immutable [`QueryTokens`] adapter composing the exact decorator chain requested by any
/// [`LanguagePack`] (`StopwordFilteredTokens(UmlautFoldedTokens(AsciiTokens))` when umlaut folding
/// is enabled, or `StopwordFilteredTokens(AsciiTokens)` otherwise).
#[derive(Clone, Copy, Debug)]
pub struct PackTokens<'a, P: ?Sized> {
    pack: &'a P,
}

impl<'a, P: ?Sized> PackTokens<'a, P> {
    /// Code-free primary constructor binding `pack`.
    #[must_use]
    pub const fn new(pack: &'a P) -> Self {
        Self { pack }
    }
}

impl<P: LanguagePack + ?Sized> QueryTokens for PackTokens<'_, P> {
    fn tokens(&self, query: &str) -> TokenList {
        self.pack.tokenize(query)
    }
}

/// Polymorphic contract supplying one language-pure OS intent & verb vocabulary.
pub trait LanguagePack {
    /// Canonical BCP-47 [`LanguageTag`] implemented by this pack.
    fn tag(&self) -> LanguageTag;

    /// Language-pure built-in intent seed vocabulary.
    fn intent_seeds(&self) -> &'static [SeedEntry];

    /// Localized display label for a built-in [`IntentKind`].
    fn intent_label(&self, intent: IntentKind) -> &'static str;

    /// Language-pure stopword list filtered from user queries.
    fn stopwords(&self) -> &'static [&'static str];

    /// Whether German-style umlaut folding (`ä/ö/ü/ß` → `ae/oe/ue/ss`) applies to this language.
    fn fold_umlauts(&self) -> bool;

    /// Tokenizes `query` using this pack's own [`QueryTokens`] decorator chain (Tell, Don't Ask).
    fn tokenize(&self, query: &str) -> TokenList {
        if self.fold_umlauts() {
            StopwordFilteredTokens::new(
                UmlautFoldedTokens::new(AsciiTokens::new()),
                self.stopwords(),
            )
            .tokens(query)
        } else {
            StopwordFilteredTokens::new(AsciiTokens::new(), self.stopwords()).tokens(query)
        }
    }

    /// Localized `(label, keywords)` for an OS [`StandardVerb`].
    fn verb_text(&self, verb: StandardVerb) -> VerbText;

    /// Language-pure vocabulary for a one-shot [`QuickAction`].
    fn quick_action_vocab(&self, action: QuickAction) -> QuickActionVocab;

    /// Localized prefixes for `SwitchTask`, `LaunchApp`, and `OpenContent` proposal labels.
    fn proposal_prefixes(&self) -> ProposalPrefixes {
        ProposalPrefixes::new("Switch to", "Launch", "Open")
    }

    /// Active-language command aliases layered on top of universal English command defaults.
    fn command_vocabulary(&self) -> CommandVocabulary {
        CommandVocabulary::english()
    }
}

impl<P: LanguagePack + ?Sized> LanguagePack for &P {
    fn tag(&self) -> LanguageTag {
        (**self).tag()
    }

    fn intent_seeds(&self) -> &'static [SeedEntry] {
        (**self).intent_seeds()
    }

    fn intent_label(&self, intent: IntentKind) -> &'static str {
        (**self).intent_label(intent)
    }

    fn stopwords(&self) -> &'static [&'static str] {
        (**self).stopwords()
    }

    fn fold_umlauts(&self) -> bool {
        (**self).fold_umlauts()
    }

    fn tokenize(&self, query: &str) -> TokenList {
        (**self).tokenize(query)
    }

    fn verb_text(&self, verb: StandardVerb) -> VerbText {
        (**self).verb_text(verb)
    }

    fn quick_action_vocab(&self, action: QuickAction) -> QuickActionVocab {
        (**self).quick_action_vocab(action)
    }

    fn proposal_prefixes(&self) -> ProposalPrefixes {
        (**self).proposal_prefixes()
    }

    fn command_vocabulary(&self) -> CommandVocabulary {
        (**self).command_vocabulary()
    }
}

/// Language-pure English built-in intent seeds (zero German false friends such as `"brief"`).
pub const EN_SEEDS: &[SeedEntry] = &[
    // SpreadsheetCreate
    SeedEntry::new(IntentKind::SpreadsheetCreate, "spreadsheet", 72),
    SeedEntry::new(IntentKind::SpreadsheetCreate, "table", 64),
    SeedEntry::new(IntentKind::SpreadsheetCreate, "excel", 68),
    SeedEntry::new(IntentKind::SpreadsheetCreate, "sheet", 60),
    SeedEntry::new(IntentKind::SpreadsheetCreate, "columns", 55),
    SeedEntry::new(IntentKind::SpreadsheetCreate, "rows", 55),
    SeedEntry::new(IntentKind::SpreadsheetCreate, "budget", 55),
    SeedEntry::new(IntentKind::SpreadsheetCreate, "expenses", 54),
    SeedEntry::new(IntentKind::SpreadsheetCreate, "calc", 40),
    SeedEntry::new(IntentKind::SpreadsheetCreate, "create", 18),
    SeedEntry::new(IntentKind::SpreadsheetCreate, "new", 14),
    // NoteCreate
    SeedEntry::new(IntentKind::NoteCreate, "note", 72),
    SeedEntry::new(IntentKind::NoteCreate, "notes", 72),
    SeedEntry::new(IntentKind::NoteCreate, "letter", 66),
    SeedEntry::new(IntentKind::NoteCreate, "text", 58),
    SeedEntry::new(IntentKind::NoteCreate, "document", 68),
    SeedEntry::new(IntentKind::NoteCreate, "write", 48),
    SeedEntry::new(IntentKind::NoteCreate, "memo", 60),
    SeedEntry::new(IntentKind::NoteCreate, "editor", 58),
    SeedEntry::new(IntentKind::NoteCreate, "draft", 54),
    SeedEntry::new(IntentKind::NoteCreate, "create", 16),
    SeedEntry::new(IntentKind::NoteCreate, "new", 12),
    // CalculatorOpen
    SeedEntry::new(IntentKind::CalculatorOpen, "calculator", 74),
    SeedEntry::new(IntentKind::CalculatorOpen, "calc", 64),
    SeedEntry::new(IntentKind::CalculatorOpen, "calculate", 64),
    SeedEntry::new(IntentKind::CalculatorOpen, "math", 58),
    SeedEntry::new(IntentKind::CalculatorOpen, "percent", 48),
    SeedEntry::new(IntentKind::CalculatorOpen, "plus", 35),
    SeedEntry::new(IntentKind::CalculatorOpen, "sum", 45),
    // SystemSettings
    SeedEntry::new(IntentKind::SystemSettings, "settings", 76),
    SeedEntry::new(IntentKind::SystemSettings, "preferences", 70),
    SeedEntry::new(IntentKind::SystemSettings, "config", 64),
    SeedEntry::new(IntentKind::SystemSettings, "wifi", 68),
    SeedEntry::new(IntentKind::SystemSettings, "brightness", 68),
    SeedEntry::new(IntentKind::SystemSettings, "volume", 68),
    SeedEntry::new(IntentKind::SystemSettings, "sound", 54),
    SeedEntry::new(IntentKind::SystemSettings, "darkmode", 65),
    SeedEntry::new(IntentKind::SystemSettings, "theme", 60),
    SeedEntry::new(IntentKind::SystemSettings, "language", 62),
    SeedEntry::new(IntentKind::SystemSettings, "display", 54),
    // ContentLibrary
    SeedEntry::new(IntentKind::ContentLibrary, "files", 78),
    SeedEntry::new(IntentKind::ContentLibrary, "file", 70),
    SeedEntry::new(IntentKind::ContentLibrary, "folder", 70),
    SeedEntry::new(IntentKind::ContentLibrary, "folders", 72),
    SeedEntry::new(IntentKind::ContentLibrary, "library", 78),
    SeedEntry::new(IntentKind::ContentLibrary, "catalog", 74),
    SeedEntry::new(IntentKind::ContentLibrary, "browse", 72),
    SeedEntry::new(IntentKind::ContentLibrary, "tags", 74),
    SeedEntry::new(IntentKind::ContentLibrary, "categories", 74),
    SeedEntry::new(IntentKind::ContentLibrary, "category", 68),
    SeedEntry::new(IntentKind::ContentLibrary, "list", 68),
    SeedEntry::new(IntentKind::ContentLibrary, "saved", 66),
    SeedEntry::new(IntentKind::ContentLibrary, "all", 54),
    SeedEntry::new(IntentKind::ContentLibrary, "notes", 56),
    // OperatorConsole
    SeedEntry::new(IntentKind::OperatorConsole, "operator", 82),
    SeedEntry::new(IntentKind::OperatorConsole, "users", 80),
    SeedEntry::new(IntentKind::OperatorConsole, "user", 74),
    SeedEntry::new(IntentKind::OperatorConsole, "accounts", 78),
    SeedEntry::new(IntentKind::OperatorConsole, "account", 72),
    SeedEntry::new(IntentKind::OperatorConsole, "admin", 74),
    SeedEntry::new(IntentKind::OperatorConsole, "console", 68),
    // BadgerMazeOpen
    SeedEntry::new(IntentKind::BadgerMazeOpen, "badger maze", 86),
    SeedEntry::new(IntentKind::BadgerMazeOpen, "maze", 78),
    SeedEntry::new(IntentKind::BadgerMazeOpen, "arcade", 76),
    SeedEntry::new(IntentKind::BadgerMazeOpen, "game", 74),
    SeedEntry::new(IntentKind::BadgerMazeOpen, "play", 60),
    // BomberBadgerOpen
    SeedEntry::new(IntentKind::BomberBadgerOpen, "bomber badger", 86),
    SeedEntry::new(IntentKind::BomberBadgerOpen, "bomber", 78),
    SeedEntry::new(IntentKind::BomberBadgerOpen, "bomb", 74),
    SeedEntry::new(IntentKind::BomberBadgerOpen, "arena", 72),
    SeedEntry::new(IntentKind::BomberBadgerOpen, "multiplayer", 70),
    // BadgerKartOpen
    SeedEntry::new(IntentKind::BadgerKartOpen, "badger kart", 88),
    SeedEntry::new(IntentKind::BadgerKartOpen, "kart", 80),
    SeedEntry::new(IntentKind::BadgerKartOpen, "racing", 76),
    SeedEntry::new(IntentKind::BadgerKartOpen, "mario kart", 74),
    SeedEntry::new(IntentKind::BadgerKartOpen, "drift", 70),
];

/// Language-pure English stopwords (`"the"` filtered, `"die"` preserved).
pub const EN_STOPWORDS: &[&str] = &[
    "i", "want", "would", "like", "to", "a", "an", "the", "please", "for", "with", "and", "or",
    "open", "my",
];

/// Language-pure German built-in intent seeds.
pub const DE_SEEDS: &[SeedEntry] = &[
    // SpreadsheetCreate
    SeedEntry::new(IntentKind::SpreadsheetCreate, "tabelle", 72),
    SeedEntry::new(IntentKind::SpreadsheetCreate, "tabellen", 72),
    SeedEntry::new(IntentKind::SpreadsheetCreate, "excel", 68),
    SeedEntry::new(IntentKind::SpreadsheetCreate, "spalten", 58),
    SeedEntry::new(IntentKind::SpreadsheetCreate, "zeilen", 58),
    SeedEntry::new(IntentKind::SpreadsheetCreate, "budget", 55),
    SeedEntry::new(IntentKind::SpreadsheetCreate, "haushaltsbuch", 68),
    SeedEntry::new(IntentKind::SpreadsheetCreate, "ausgaben", 54),
    SeedEntry::new(IntentKind::SpreadsheetCreate, "kalkulation", 64),
    SeedEntry::new(IntentKind::SpreadsheetCreate, "erstellen", 18),
    SeedEntry::new(IntentKind::SpreadsheetCreate, "neue", 14),
    SeedEntry::new(IntentKind::SpreadsheetCreate, "neu", 14),
    // NoteCreate
    SeedEntry::new(IntentKind::NoteCreate, "notiz", 72),
    SeedEntry::new(IntentKind::NoteCreate, "notizen", 72),
    SeedEntry::new(IntentKind::NoteCreate, "brief", 68),
    SeedEntry::new(IntentKind::NoteCreate, "text", 58),
    SeedEntry::new(IntentKind::NoteCreate, "dokument", 68),
    SeedEntry::new(IntentKind::NoteCreate, "schreiben", 48),
    SeedEntry::new(IntentKind::NoteCreate, "aufschreiben", 62),
    SeedEntry::new(IntentKind::NoteCreate, "memo", 58),
    SeedEntry::new(IntentKind::NoteCreate, "erstellen", 16),
    SeedEntry::new(IntentKind::NoteCreate, "neue", 12),
    SeedEntry::new(IntentKind::NoteCreate, "neu", 12),
    // CalculatorOpen
    SeedEntry::new(IntentKind::CalculatorOpen, "rechner", 74),
    SeedEntry::new(IntentKind::CalculatorOpen, "taschenrechner", 76),
    SeedEntry::new(IntentKind::CalculatorOpen, "rechnen", 62),
    SeedEntry::new(IntentKind::CalculatorOpen, "berechnen", 62),
    SeedEntry::new(IntentKind::CalculatorOpen, "mathe", 58),
    SeedEntry::new(IntentKind::CalculatorOpen, "prozent", 50),
    SeedEntry::new(IntentKind::CalculatorOpen, "plus", 35),
    SeedEntry::new(IntentKind::CalculatorOpen, "summe", 46),
    // SystemSettings
    SeedEntry::new(IntentKind::SystemSettings, "einstellungen", 76),
    SeedEntry::new(IntentKind::SystemSettings, "einstellung", 72),
    SeedEntry::new(IntentKind::SystemSettings, "konfiguration", 66),
    SeedEntry::new(IntentKind::SystemSettings, "wlan", 68),
    SeedEntry::new(IntentKind::SystemSettings, "helligkeit", 68),
    SeedEntry::new(IntentKind::SystemSettings, "lautstaerke", 68),
    SeedEntry::new(IntentKind::SystemSettings, "ton", 52),
    SeedEntry::new(IntentKind::SystemSettings, "dunkelmodus", 66),
    SeedEntry::new(IntentKind::SystemSettings, "design", 58),
    SeedEntry::new(IntentKind::SystemSettings, "sprache", 62),
    SeedEntry::new(IntentKind::SystemSettings, "anzeige", 54),
    // ContentLibrary
    SeedEntry::new(IntentKind::ContentLibrary, "dateien", 78),
    SeedEntry::new(IntentKind::ContentLibrary, "datei", 72),
    SeedEntry::new(IntentKind::ContentLibrary, "ordner", 72),
    SeedEntry::new(IntentKind::ContentLibrary, "bibliothek", 78),
    SeedEntry::new(IntentKind::ContentLibrary, "katalog", 74),
    SeedEntry::new(IntentKind::ContentLibrary, "uebersicht", 74),
    SeedEntry::new(IntentKind::ContentLibrary, "auflisten", 74),
    SeedEntry::new(IntentKind::ContentLibrary, "liste", 70),
    SeedEntry::new(IntentKind::ContentLibrary, "kategorien", 74),
    SeedEntry::new(IntentKind::ContentLibrary, "kategorie", 68),
    SeedEntry::new(IntentKind::ContentLibrary, "tags", 74),
    SeedEntry::new(IntentKind::ContentLibrary, "gespeichert", 66),
    SeedEntry::new(IntentKind::ContentLibrary, "alle", 54),
    SeedEntry::new(IntentKind::ContentLibrary, "notizen", 56),
    // OperatorConsole
    SeedEntry::new(IntentKind::OperatorConsole, "operator", 82),
    SeedEntry::new(IntentKind::OperatorConsole, "benutzer", 82),
    SeedEntry::new(IntentKind::OperatorConsole, "nutzer", 76),
    SeedEntry::new(IntentKind::OperatorConsole, "konten", 78),
    SeedEntry::new(IntentKind::OperatorConsole, "konto", 72),
    SeedEntry::new(IntentKind::OperatorConsole, "konsole", 72),
    SeedEntry::new(IntentKind::OperatorConsole, "verwaltung", 70),
    // BadgerMazeOpen
    SeedEntry::new(IntentKind::BadgerMazeOpen, "badger maze", 86),
    SeedEntry::new(IntentKind::BadgerMazeOpen, "labyrinth", 78),
    SeedEntry::new(IntentKind::BadgerMazeOpen, "arcade", 76),
    SeedEntry::new(IntentKind::BadgerMazeOpen, "spiel", 76),
    SeedEntry::new(IntentKind::BadgerMazeOpen, "spielen", 72),
    // BomberBadgerOpen
    SeedEntry::new(IntentKind::BomberBadgerOpen, "bomber badger", 86),
    SeedEntry::new(IntentKind::BomberBadgerOpen, "bomber", 78),
    SeedEntry::new(IntentKind::BomberBadgerOpen, "bombe", 74),
    SeedEntry::new(IntentKind::BomberBadgerOpen, "arena", 72),
    SeedEntry::new(IntentKind::BomberBadgerOpen, "mehrspieler", 70),
    // BadgerKartOpen
    SeedEntry::new(IntentKind::BadgerKartOpen, "badger kart", 88),
    SeedEntry::new(IntentKind::BadgerKartOpen, "kart", 80),
    SeedEntry::new(IntentKind::BadgerKartOpen, "rennen", 76),
    SeedEntry::new(IntentKind::BadgerKartOpen, "mario kart", 74),
    SeedEntry::new(IntentKind::BadgerKartOpen, "drift", 70),
];

/// Language-pure German stopwords (`"die"` filtered, `"the"` preserved).
pub const DE_STOPWORDS: &[&str] = &[
    "ich", "moechte", "will", "brauche", "bitte", "eine", "einen", "ein", "der", "die", "das",
    "fuer", "mit", "und", "oder", "auf", "im", "in", "zu", "mir", "mal", "gerne", "oeffnen",
    "meine", "mein",
];

/// Concrete language-pure English [`LanguagePack`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EnglishPack;

impl EnglishPack {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl LanguagePack for EnglishPack {
    fn tag(&self) -> LanguageTag {
        LanguageTag::EN
    }

    fn intent_seeds(&self) -> &'static [SeedEntry] {
        EN_SEEDS
    }

    fn intent_label(&self, intent: IntentKind) -> &'static str {
        match intent {
            IntentKind::SpreadsheetCreate => "Create new spreadsheet",
            IntentKind::NoteCreate => "Create new note / document",
            IntentKind::CalculatorOpen => "Open calculator",
            IntentKind::SystemSettings => "Open system settings",
            IntentKind::ContentLibrary => "Browse all files & tags",
            IntentKind::OperatorConsole => "Open Operator Console (Users)",
            IntentKind::BadgerMazeOpen => "Play Badger Maze",
            IntentKind::BomberBadgerOpen => "Play Bomber Badger",
            IntentKind::BadgerKartOpen => "Play Badger Kart",
            IntentKind::WebSearch => "Search the web",
        }
    }

    fn stopwords(&self) -> &'static [&'static str] {
        EN_STOPWORDS
    }

    fn fold_umlauts(&self) -> bool {
        false
    }

    fn tokenize(&self, query: &str) -> TokenList {
        StopwordFilteredTokens::new(AsciiTokens::new(), EN_STOPWORDS).tokens(query)
    }

    fn verb_text(&self, verb: StandardVerb) -> VerbText {
        match verb {
            StandardVerb::Undo => VerbText::new("Undo", "undo revert"),
            StandardVerb::Redo => VerbText::new("Redo", "redo restore"),
            StandardVerb::Copy => VerbText::new("Copy", "copy yank"),
            StandardVerb::Cut => VerbText::new("Cut", "cut"),
            StandardVerb::Paste => VerbText::new("Paste", "paste insert"),
            StandardVerb::Bold => VerbText::new("Bold", "bold strong"),
            StandardVerb::Italic => VerbText::new("Italic", "italic emphasis"),
            StandardVerb::Heading => VerbText::new("Heading", "heading header"),
            StandardVerb::List => VerbText::new("List", "list bullet item"),
            StandardVerb::ZoomIn => VerbText::new("Zoom In", "zoom in detail"),
            StandardVerb::ZoomOut => VerbText::new("Zoom Out", "zoom out outline"),
            StandardVerb::LineStart => VerbText::new("Line Start", "line start home beginning"),
            StandardVerb::LineEnd => VerbText::new("Line End", "line end"),
            StandardVerb::DocStart => VerbText::new("Document Start", "document doc start top"),
            StandardVerb::DocEnd => VerbText::new("Document End", "document doc end bottom"),
            StandardVerb::PrevWord => VerbText::new("Previous Word", "previous prev word"),
            StandardVerb::NextWord => VerbText::new("Next Word", "next word"),
            StandardVerb::MoveLineUp => VerbText::new("Move Line Up", "move line up"),
            StandardVerb::MoveLineDown => VerbText::new("Move Line Down", "move line down"),
            StandardVerb::NextDiagnostic => {
                VerbText::new("Next Diagnostic", "next diagnostic error warning")
            }
            StandardVerb::ToggleMode => {
                VerbText::new("Toggle Write / Navigate", "toggle mode write navigate")
            }
            StandardVerb::Save => VerbText::new("Save", "save store persist write checkpoint"),
            StandardVerb::PreviousVersion => VerbText::new(
                "Previous Version",
                "previous version history snapshot earlier",
            ),
        }
    }

    fn quick_action_vocab(&self, action: QuickAction) -> QuickActionVocab {
        match action {
            QuickAction::ToggleDarkMode => QuickActionVocab::new(
                "Toggle Dark / Light Mode",
                "Toggled appearance theme",
                &["dark", "darkmode", "lightmode", "theme"],
                &[("dark", "mode"), ("light", "mode")],
            ),
            QuickAction::VolumeUp => QuickActionVocab::new(
                "Volume Up",
                "Volume increased",
                &["louder", "volup"],
                &[("volume", "up")],
            ),
            QuickAction::VolumeDown => QuickActionVocab::new(
                "Volume Down",
                "Volume decreased",
                &["quieter", "voldown"],
                &[("volume", "down")],
            ),
            QuickAction::ToggleMute => QuickActionVocab::new(
                "Toggle Mute",
                "Toggled mute",
                &["mute"],
                &[("volume", "mute"), ("audio", "mute")],
            ),
            QuickAction::BrightnessUp => QuickActionVocab::new(
                "Brightness Up",
                "Brightness increased",
                &["brighter"],
                &[("brightness", "up")],
            ),
            QuickAction::BrightnessDown => QuickActionVocab::new(
                "Brightness Down",
                "Brightness decreased",
                &["dimmer"],
                &[("brightness", "down")],
            ),
        }
    }

    fn proposal_prefixes(&self) -> ProposalPrefixes {
        ProposalPrefixes::new("Switch to", "Launch", "Open")
    }
}

/// Concrete language-pure German [`LanguagePack`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GermanPack;

impl GermanPack {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl LanguagePack for GermanPack {
    fn tag(&self) -> LanguageTag {
        LanguageTag::DE
    }

    fn intent_seeds(&self) -> &'static [SeedEntry] {
        DE_SEEDS
    }

    fn intent_label(&self, intent: IntentKind) -> &'static str {
        match intent {
            IntentKind::SpreadsheetCreate => "Neue Tabelle erstellen",
            IntentKind::NoteCreate => "Neue Notiz / Dokument erstellen",
            IntentKind::CalculatorOpen => "Rechner öffnen",
            IntentKind::SystemSettings => "Systemeinstellungen öffnen",
            IntentKind::ContentLibrary => "Alle Dateien & Tags",
            IntentKind::OperatorConsole => "Operator-Konsole (Benutzer)",
            IntentKind::BadgerMazeOpen => "Badger Maze spielen",
            IntentKind::BomberBadgerOpen => "Bomber Badger spielen",
            IntentKind::BadgerKartOpen => "Badger Kart spielen",
            IntentKind::WebSearch => "Im Web suchen",
        }
    }

    fn stopwords(&self) -> &'static [&'static str] {
        DE_STOPWORDS
    }

    fn fold_umlauts(&self) -> bool {
        true
    }

    fn tokenize(&self, query: &str) -> TokenList {
        StopwordFilteredTokens::new(UmlautFoldedTokens::new(AsciiTokens::new()), DE_STOPWORDS)
            .tokens(query)
    }

    fn verb_text(&self, verb: StandardVerb) -> VerbText {
        match verb {
            StandardVerb::Undo => VerbText::new("Rückgängig", "rueckgaengig widerrufen"),
            StandardVerb::Redo => VerbText::new("Wiederherstellen", "wiederherstellen nochmal"),
            StandardVerb::Copy => VerbText::new("Kopieren", "kopieren"),
            StandardVerb::Cut => VerbText::new("Ausschneiden", "ausschneiden"),
            StandardVerb::Paste => VerbText::new("Einfügen", "einfuegen"),
            StandardVerb::Bold => VerbText::new("Fett", "fett stark"),
            StandardVerb::Italic => VerbText::new("Kursiv", "kursiv schraeg"),
            StandardVerb::Heading => VerbText::new("Überschrift", "ueberschrift"),
            StandardVerb::List => VerbText::new("Liste", "liste aufzaehlung"),
            StandardVerb::ZoomIn => VerbText::new("Vergrößern", "vergroessern detail reinzoomen"),
            StandardVerb::ZoomOut => {
                VerbText::new("Verkleinern", "verkleinern uebersicht rauszoomen")
            }
            StandardVerb::LineStart => VerbText::new("Zeilenanfang", "zeilenanfang anfang zeile"),
            StandardVerb::LineEnd => VerbText::new("Zeilenende", "zeilenende ende zeile"),
            StandardVerb::DocStart => VerbText::new("Dokumentanfang", "dokumentanfang oben"),
            StandardVerb::DocEnd => VerbText::new("Dokumentende", "dokumentende unten"),
            StandardVerb::PrevWord => VerbText::new("Vorheriges Wort", "vorheriges wort zurueck"),
            StandardVerb::NextWord => VerbText::new("Nächstes Wort", "naechstes wort weiter"),
            StandardVerb::MoveLineUp => {
                VerbText::new("Zeile nach oben", "zeile hoch oben verschieben")
            }
            StandardVerb::MoveLineDown => {
                VerbText::new("Zeile nach unten", "zeile runter unten verschieben")
            }
            StandardVerb::NextDiagnostic => {
                VerbText::new("Nächste Diagnose", "naechste diagnose fehler warnung")
            }
            StandardVerb::ToggleMode => VerbText::new(
                "Schreiben / Navigieren",
                "modus wechseln schreiben navigieren",
            ),
            StandardVerb::Save => {
                VerbText::new("Speichern", "speichern sichern ablegen meilenstein")
            }
            StandardVerb::PreviousVersion => VerbText::new(
                "Vorherige Version",
                "vorherige version verlauf schnappschuss frueher",
            ),
        }
    }

    fn quick_action_vocab(&self, action: QuickAction) -> QuickActionVocab {
        match action {
            QuickAction::ToggleDarkMode => QuickActionVocab::new(
                "Dunkel- / Hellmodus umschalten",
                "Darstellung umgeschaltet",
                &["dunkelmodus", "hellmodus", "nachtmodus"],
                &[("dunkel", "modus"), ("hell", "modus")],
            ),
            QuickAction::VolumeUp => QuickActionVocab::new(
                "Lauter",
                "Lautstärke erhöht",
                &["lauter"],
                &[("ton", "lauter"), ("lautstaerke", "hoch")],
            ),
            QuickAction::VolumeDown => QuickActionVocab::new(
                "Leiser",
                "Lautstärke verringert",
                &["leiser"],
                &[("ton", "leiser"), ("lautstaerke", "runter")],
            ),
            QuickAction::ToggleMute => QuickActionVocab::new(
                "Stummschalten",
                "Stummschaltung umgeschaltet",
                &["stumm", "tonaus", "lautlos"],
                &[("ton", "aus")],
            ),
            QuickAction::BrightnessUp => QuickActionVocab::new(
                "Heller",
                "Helligkeit erhöht",
                &["heller"],
                &[("helligkeit", "hoch")],
            ),
            QuickAction::BrightnessDown => QuickActionVocab::new(
                "Dunkler",
                "Helligkeit verringert",
                &["dunkler"],
                &[("helligkeit", "runter")],
            ),
        }
    }

    fn proposal_prefixes(&self) -> ProposalPrefixes {
        ProposalPrefixes::new("Wechseln zu", "Starten", "Öffnen")
            .with_metadata(MetadataPrefixes::german())
            .with_placeholders(CommandPlaceholders::german())
    }

    fn command_vocabulary(&self) -> CommandVocabulary {
        CommandVocabulary::german()
    }
}

/// Single OS boundary resolving an open BCP-47 [`LanguageTag`] into one built-in
/// [`LanguagePack`] via [`LanguageTag::resolve_fallback`] (`"de-DE"` → `DE`, `"fr"` → `EN`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemLanguagePack {
    English(EnglishPack),
    German(GermanPack),
}

impl SystemLanguagePack {
    /// Supported built-in OS language packs in canonical order.
    pub const SUPPORTED: [LanguageTag; 2] = [LanguageTag::EN, LanguageTag::DE];

    /// Deterministic English default pack.
    #[must_use]
    pub const fn english() -> Self {
        Self::English(EnglishPack::new())
    }

    /// Built-in German pack.
    #[must_use]
    pub const fn german() -> Self {
        Self::German(GermanPack::new())
    }

    /// Resolves `tag` through the open [`DefaultLocalized`] decorator chain (`exact → base → EN`).
    #[must_use]
    pub fn for_language(tag: LanguageTag) -> Self {
        DefaultLocalized::new(
            LanguageEntry::new(LanguageTag::DE, Self::german()),
            Self::english(),
        )
        .resolve(tag)
    }
}

impl Default for SystemLanguagePack {
    fn default() -> Self {
        Self::english()
    }
}

impl LanguagePack for SystemLanguagePack {
    fn tag(&self) -> LanguageTag {
        match self {
            Self::English(p) => p.tag(),
            Self::German(p) => p.tag(),
        }
    }

    fn intent_seeds(&self) -> &'static [SeedEntry] {
        match self {
            Self::English(p) => p.intent_seeds(),
            Self::German(p) => p.intent_seeds(),
        }
    }

    fn intent_label(&self, intent: IntentKind) -> &'static str {
        match self {
            Self::English(p) => p.intent_label(intent),
            Self::German(p) => p.intent_label(intent),
        }
    }

    fn stopwords(&self) -> &'static [&'static str] {
        match self {
            Self::English(p) => p.stopwords(),
            Self::German(p) => p.stopwords(),
        }
    }

    fn fold_umlauts(&self) -> bool {
        match self {
            Self::English(p) => p.fold_umlauts(),
            Self::German(p) => p.fold_umlauts(),
        }
    }

    fn tokenize(&self, query: &str) -> TokenList {
        match self {
            Self::English(p) => p.tokenize(query),
            Self::German(p) => p.tokenize(query),
        }
    }

    fn verb_text(&self, verb: StandardVerb) -> VerbText {
        match self {
            Self::English(p) => p.verb_text(verb),
            Self::German(p) => p.verb_text(verb),
        }
    }

    fn quick_action_vocab(&self, action: QuickAction) -> QuickActionVocab {
        match self {
            Self::English(p) => p.quick_action_vocab(action),
            Self::German(p) => p.quick_action_vocab(action),
        }
    }

    fn proposal_prefixes(&self) -> ProposalPrefixes {
        match self {
            Self::English(p) => p.proposal_prefixes(),
            Self::German(p) => p.proposal_prefixes(),
        }
    }

    fn command_vocabulary(&self) -> CommandVocabulary {
        match self {
            Self::English(p) => p.command_vocabulary(),
            Self::German(p) => p.command_vocabulary(),
        }
    }
}

/// [`LanguagePack`] decorator composing a `primary` pack with a `fallback` pack so partial
/// translations (e.g. community or regional packs) fall back deterministically per missing entry
/// without duplicating complete catalogs.
#[derive(Clone, Copy, Debug)]
pub struct FallbackLanguagePack<P, F> {
    primary: P,
    fallback: F,
}

impl<P, F> FallbackLanguagePack<P, F> {
    /// Code-free primary constructor composing `primary` over `fallback`.
    #[must_use]
    pub const fn new(primary: P, fallback: F) -> Self {
        Self { primary, fallback }
    }
}

impl<P: LanguagePack, F: LanguagePack> LanguagePack for FallbackLanguagePack<P, F> {
    fn tag(&self) -> LanguageTag {
        self.primary.tag()
    }

    fn intent_seeds(&self) -> &'static [SeedEntry] {
        let seeds = self.primary.intent_seeds();
        if seeds.is_empty() {
            self.fallback.intent_seeds()
        } else {
            seeds
        }
    }

    fn intent_label(&self, intent: IntentKind) -> &'static str {
        let label = self.primary.intent_label(intent);
        if label.is_empty() {
            self.fallback.intent_label(intent)
        } else {
            label
        }
    }

    fn stopwords(&self) -> &'static [&'static str] {
        let words = self.primary.stopwords();
        if words.is_empty() {
            self.fallback.stopwords()
        } else {
            words
        }
    }

    fn fold_umlauts(&self) -> bool {
        self.primary.fold_umlauts()
    }

    fn verb_text(&self, verb: StandardVerb) -> VerbText {
        let text = self.primary.verb_text(verb);
        if text.is_empty() {
            self.fallback.verb_text(verb)
        } else {
            text
        }
    }

    fn quick_action_vocab(&self, action: QuickAction) -> QuickActionVocab {
        let vocab = self.primary.quick_action_vocab(action);
        if vocab.label().is_empty() {
            self.fallback.quick_action_vocab(action)
        } else {
            vocab
        }
    }

    fn proposal_prefixes(&self) -> ProposalPrefixes {
        let p = self.primary.proposal_prefixes();
        if p.switch_to().is_empty() {
            self.fallback.proposal_prefixes()
        } else {
            p
        }
    }

    fn command_vocabulary(&self) -> CommandVocabulary {
        let vocab = self.primary.command_vocabulary();
        if vocab == CommandVocabulary::english() {
            self.fallback.command_vocabulary()
        } else {
            vocab
        }
    }
}

/// Deterministic zero-heap [`LanguagePack`] fake for isolated unit tests.
#[derive(Clone, Copy, Debug)]
pub struct FakeLanguagePack {
    tag: LanguageTag,
    seeds: &'static [SeedEntry],
    stopwords: &'static [&'static str],
    fold_umlauts: bool,
    verb_override: Option<(StandardVerb, VerbText)>,
}

impl FakeLanguagePack {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        tag: LanguageTag,
        seeds: &'static [SeedEntry],
        stopwords: &'static [&'static str],
        fold_umlauts: bool,
        verb_override: Option<(StandardVerb, VerbText)>,
    ) -> Self {
        Self {
            tag,
            seeds,
            stopwords,
            fold_umlauts,
            verb_override,
        }
    }

    /// Secondary constructor for a minimal custom-tag fake with no verb override.
    #[must_use]
    pub const fn with_seeds(
        tag: LanguageTag,
        seeds: &'static [SeedEntry],
        stopwords: &'static [&'static str],
    ) -> Self {
        Self::new(tag, seeds, stopwords, false, None)
    }
}

impl LanguagePack for FakeLanguagePack {
    fn tag(&self) -> LanguageTag {
        self.tag
    }

    fn intent_seeds(&self) -> &'static [SeedEntry] {
        self.seeds
    }

    fn intent_label(&self, _intent: IntentKind) -> &'static str {
        ""
    }

    fn stopwords(&self) -> &'static [&'static str] {
        self.stopwords
    }

    fn fold_umlauts(&self) -> bool {
        self.fold_umlauts
    }

    fn verb_text(&self, verb: StandardVerb) -> VerbText {
        match self.verb_override {
            Some((target, text)) if target == verb => text,
            _ => VerbText::new("", ""),
        }
    }

    fn quick_action_vocab(&self, _action: QuickAction) -> QuickActionVocab {
        QuickActionVocab::new("", "", &[], &[])
    }

    fn proposal_prefixes(&self) -> ProposalPrefixes {
        ProposalPrefixes::new("", "", "")
    }
}
