//! # `badger-intent`
//!
//! LLM-free probabilistic intent resolution engine for Badger OS, pure `#![no_std]`,
//! `#![forbid(unsafe_code)]`, and zero-heap:
//! - **Language-Pure Seed Vocabularies ([`LanguagePack`]):** Exactly one language pack active per
//!   context (zero cross-language false friends), with composable tokenization decorators
//!   ([`AsciiTokens`], [`UmlautFoldedTokens`], [`StopwordFilteredTokens`]).
//! - **Typo Tolerance:** Language-aware normalization, stop-word filtering,
//!   prefix matching, and bounded Levenshtein edit distance.
//! - **Fixed-Point Probabilistic Scoring & Online Learning:** Combines seed evidence with
//!   per-user, per-[`LanguageTag`] learned token associations and bounded *frecency* weights
//!   (`UserIntentProfile`).
//! - **Confidence Threshold & Web Fallback:** Promotes [`IntentKind::WebSearch`] to Rank #1
//!   whenever no local intent reaches [`CONFIDENCE_THRESHOLD`].
//! - **Strict `Offline` vs. `Internet-Only` Boundary:** Classification runs completely offline;
//!   external queries only cross the [`WebSearch`] boundary upon explicit user confirmation.

#![no_std]
#![forbid(unsafe_code)]

pub mod dispatch;
pub mod language;
pub mod profile_store;
pub mod prompt;
pub mod resolver;
pub mod web;

use core::fmt;

pub use badger_abi::{LanguageTag, LanguageTagFault};
pub use badger_storage::{ContentKind, ContentTag, ContentTitle, MAX_RECORD_TAGS};
pub use dispatch::{
    AuditedRoute, DispatchAuditEvent, DispatchAuditSink, DispatchFault, DispatchOutcome,
    DomainIsolatedRoute, FakeAudio, FakeIntentRoute, FakeSystemAction, FakeTheme, FocusDisposition,
    FocusPreservedRoute, FollowUpState, IntentRequest, IntentRoute, OfflineOnlyRoute,
    RingDispatchLog, StatelessIntentSurface, SystemAction, TargetAppKind,
    DEFAULT_DISPATCH_AUDIT_CAP, DEFAULT_MAX_ISOLATED_APPS, MAX_CONFIRMATION_BYTES,
};
pub use language::{
    AsciiTokens, CommandPlaceholders, CommandVocabulary, EnglishPack, FakeLanguagePack,
    FallbackLanguagePack, GermanPack, LanguagePack, MetadataPrefixes, PackTokens, ProposalPrefixes,
    QueryTokens, QuickActionVocab, SeedEntry, StopwordFilteredTokens, SystemLanguagePack,
    UmlautFoldedTokens, VerbText, DE_SEEDS, DE_STOPWORDS, EN_SEEDS, EN_STOPWORDS,
};
pub use profile_store::{
    AuditedProfileVault, CachedProfileVault, FakeProfileVault, ProfileAuditEvent, ProfileAuditSink,
    ProfileFault, ProfileVault, ReadOnlyProfileVault, RealmProfileVault, RingProfileLog,
    DEFAULT_PROFILE_AUDIT_CAP, DEFAULT_PROFILE_PATH, PROFILE_FORMAT_VERSION, PROFILE_MAGIC,
    PROFILE_MAX_ENCODED_BYTES,
};
pub use prompt::{
    CalcCommand, CommandInvocation, ContentCommands, DesktopCommands, FakePromptGrammar,
    GlobalCommands, IntentPrompt, NoCommands, PromptCommandKind, PromptGrammar, RenameCommand,
    SearchCommand, TagCommand, WebCommand,
};
pub use resolver::{
    text_matches_needle, AppCommandLookup, AppCommandSpec, ChainedInlineSource, CommandText,
    ContentBodySearch, ContentSearchLookup, ContentTarget, FakeBodySearch, FakeIntentLookup,
    InlineAnswer, InlineAnswerLookup, InlineAnswerSource, IntentCommandLookup, IntentLookup,
    ManifestIntentEntry, ManifestLookup, NoBodySearch, OfflineOnlyLookup, OpenTaskLookup,
    OpenTaskRef, PrefixedInlineSource, ProposalList, QuickAction, QuickActionLookup,
    RankedProposal, RenameContentLookup, ResolvedAction, StandardVerb, StickyIntentLookup,
    TagContentLookup, TagEdit, DEFAULT_MAX_MANIFEST_ENTRIES, DEFAULT_MAX_OPEN_TASKS,
    MAX_ENTRY_SEEDS, MAX_PROPOSAL_LABEL_BYTES, MAX_PROPOSAL_TITLE_BYTES, MAX_SHORTCUT_BADGE_BYTES,
    MAX_STICKY_QUERY_BYTES,
};
pub use web::{FakeWebSearch, FixedStr, WebResult, WebSearch, WebSearchResults, MAX_WEB_RESULTS};

/// Maximum number of ranked suggestions returned for live type-ahead.
pub const MAX_SUGGESTIONS: usize = 4;

/// Maximum tokens parsed from a single user query.
pub const MAX_QUERY_TOKENS: usize = 12;

/// Maximum normalized byte length of a single token.
pub const MAX_TOKEN_BYTES: usize = 24;

/// Maximum learned `(token_hash, intent)` associations stored in a [`UserIntentProfile`].
pub const MAX_LEARNED_ASSOCIATIONS: usize = 64;

/// Minimum local confidence (0..=100) required before a local action outranks Web Search.
pub const CONFIDENCE_THRESHOLD: u8 = 45;

/// Number of distinct local (non-web) intents.
pub(crate) const LOCAL_INTENT_COUNT: usize = 9;

/// Supported high-level user intents.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IntentKind {
    /// Create a new spreadsheet / table (`"neue tabelle erstellen"`, `"new spreadsheet"`).
    SpreadsheetCreate,
    /// Create a new text note or letter (`"brief schreiben"`, `"new note"`).
    NoteCreate,
    /// Open or evaluate with the calculator (`"rechner"`, `"calculator"`).
    CalculatorOpen,
    /// Open or adjust system settings (`"einstellungen"`, `"brightness"`).
    SystemSettings,
    /// Browse and filter all saved content-addressed files & categories (`"dateien"`, `"files"`).
    ContentLibrary,
    /// Open the Trusted-Path System Operator Console (`"operator"`, `"benutzer"`, `"users"`).
    OperatorConsole,
    /// Launch the built-in arcade Badger Maze game (`"badger maze"`, `"maze"`, `"spiel"`, `"game"`).
    BadgerMazeOpen,
    /// Launch the built-in 4-player Bomber Badger arena game (`"bomber badger"`, `"bombe"`).
    BomberBadgerOpen,
    /// Launch the built-in Mode-7 4-player Badger Kart racer (`"badger kart"`, `"kart"`, `"rennen"`).
    BadgerKartOpen,
    /// Search the internet via the isolated `Internet-Only` broker (`"Rezept Pfannkuchen"`).
    WebSearch,
}

impl IntentKind {
    /// All local (non-web) intents in canonical index order.
    pub const LOCAL: [Self; LOCAL_INTENT_COUNT] = [
        Self::SpreadsheetCreate,
        Self::NoteCreate,
        Self::CalculatorOpen,
        Self::SystemSettings,
        Self::ContentLibrary,
        Self::OperatorConsole,
        Self::BadgerMazeOpen,
        Self::BomberBadgerOpen,
        Self::BadgerKartOpen,
    ];

    /// Numeric index for local intents (`0..LOCAL_INTENT_COUNT`).
    #[must_use]
    const fn local_index(self) -> Option<usize> {
        match self {
            Self::SpreadsheetCreate => Some(0),
            Self::NoteCreate => Some(1),
            Self::CalculatorOpen => Some(2),
            Self::SystemSettings => Some(3),
            Self::ContentLibrary => Some(4),
            Self::OperatorConsole => Some(5),
            Self::BadgerMazeOpen => Some(6),
            Self::BomberBadgerOpen => Some(7),
            Self::BadgerKartOpen => Some(8),
            Self::WebSearch => None,
        }
    }

    /// Human-readable action label shown in the Central Intent Surface.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::SpreadsheetCreate => "Create new spreadsheet",
            Self::NoteCreate => "Create new note / document",
            Self::CalculatorOpen => "Open calculator",
            Self::SystemSettings => "Open system settings",
            Self::ContentLibrary => "Browse all files & tags",
            Self::OperatorConsole => "Open Operator Console (Users)",
            Self::BadgerMazeOpen => "Play Badger Maze",
            Self::BomberBadgerOpen => "Play Bomber Badger",
            Self::BadgerKartOpen => "Play Badger Kart",
            Self::WebSearch => "Search the web",
        }
    }

    /// Short category badge shown next to the suggestion.
    #[must_use]
    pub const fn category(self) -> &'static str {
        match self {
            Self::SpreadsheetCreate
            | Self::NoteCreate
            | Self::CalculatorOpen
            | Self::ContentLibrary
            | Self::BadgerMazeOpen
            | Self::BomberBadgerOpen
            | Self::BadgerKartOpen => "Local Action",
            Self::SystemSettings | Self::OperatorConsole => "System",
            Self::WebSearch => "Web Search",
        }
    }

    /// Stable wire-format tag for binary persistence in [`UserIntentProfile`].
    #[must_use]
    pub(crate) const fn to_tag(self) -> u8 {
        match self {
            Self::SpreadsheetCreate => 0,
            Self::NoteCreate => 1,
            Self::CalculatorOpen => 2,
            Self::SystemSettings => 3,
            Self::WebSearch => 4,
            Self::ContentLibrary => 5,
            Self::OperatorConsole => 6,
            Self::BadgerMazeOpen => 7,
            Self::BomberBadgerOpen => 8,
            Self::BadgerKartOpen => 9,
        }
    }

    /// Decodes a wire-format tag back into an [`IntentKind`].
    #[must_use]
    pub(crate) const fn from_tag(tag: u8) -> Option<Self> {
        match tag {
            0 => Some(Self::SpreadsheetCreate),
            1 => Some(Self::NoteCreate),
            2 => Some(Self::CalculatorOpen),
            3 => Some(Self::SystemSettings),
            4 => Some(Self::WebSearch),
            5 => Some(Self::ContentLibrary),
            6 => Some(Self::OperatorConsole),
            7 => Some(Self::BadgerMazeOpen),
            8 => Some(Self::BomberBadgerOpen),
            9 => Some(Self::BadgerKartOpen),
            _ => None,
        }
    }

    /// Canonical declarative manifest identifier (e.g., `"spreadsheet.create"`).
    #[must_use]
    pub const fn manifest_key(self) -> &'static str {
        match self {
            Self::SpreadsheetCreate => "spreadsheet.create",
            Self::NoteCreate => "note.create",
            Self::CalculatorOpen => "calc.open",
            Self::SystemSettings => "system.settings",
            Self::ContentLibrary => "content.library",
            Self::OperatorConsole => "system.operator",
            Self::BadgerMazeOpen => "game.badger_maze",
            Self::BomberBadgerOpen => "game.bomber_badger",
            Self::BadgerKartOpen => "game.badger_kart",
            Self::WebSearch => "web.search",
        }
    }

    /// Parses a canonical manifest identifier into an [`IntentKind`].
    #[must_use]
    pub fn from_manifest_key(key: &str) -> Option<Self> {
        match key.trim() {
            "spreadsheet.create" => Some(Self::SpreadsheetCreate),
            "note.create" => Some(Self::NoteCreate),
            "calc.open" => Some(Self::CalculatorOpen),
            "system.settings" => Some(Self::SystemSettings),
            "content.library" => Some(Self::ContentLibrary),
            "system.operator" => Some(Self::OperatorConsole),
            "game.badger_maze" => Some(Self::BadgerMazeOpen),
            "game.bomber_badger" => Some(Self::BomberBadgerOpen),
            "game.badger_kart" => Some(Self::BadgerKartOpen),
            "web.search" => Some(Self::WebSearch),
            _ => None,
        }
    }
}

impl fmt::Display for IntentKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// A single ranked intent suggestion produced for a user query.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IntentSuggestion {
    intent: IntentKind,
    confidence: u8,
    score: u32,
}

impl IntentSuggestion {
    /// Creates a new [`IntentSuggestion`].
    #[must_use]
    pub const fn new(intent: IntentKind, confidence: u8, score: u32) -> Self {
        Self {
            intent,
            confidence,
            score,
        }
    }

    /// Matched [`IntentKind`].
    #[must_use]
    pub const fn intent(self) -> IntentKind {
        self.intent
    }

    /// Normalized confidence percentage (`0..=100`).
    #[must_use]
    pub const fn confidence(self) -> u8 {
        self.confidence
    }

    /// Raw internal evidence score used for ranking.
    #[must_use]
    pub const fn score(self) -> u32 {
        self.score
    }
}

/// Fixed-capacity ranked list of [`IntentSuggestion`]s for live type-ahead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SuggestionList {
    items: [Option<IntentSuggestion>; MAX_SUGGESTIONS],
    len: usize,
}

impl SuggestionList {
    /// Creates an empty [`SuggestionList`].
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            items: [None; MAX_SUGGESTIONS],
            len: 0,
        }
    }

    fn push(&mut self, item: IntentSuggestion) {
        if self.len < MAX_SUGGESTIONS {
            self.items[self.len] = Some(item);
            self.len += 1;
        }
    }

    /// Number of ranked suggestions.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` when empty.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Returns the suggestion at `index`, if present.
    #[must_use]
    pub fn get(&self, index: usize) -> Option<IntentSuggestion> {
        if index < self.len {
            self.items[index]
        } else {
            None
        }
    }

    /// Top-ranked suggestion (triggered by pressing `Enter`).
    #[must_use]
    pub fn top(&self) -> Option<IntentSuggestion> {
        self.get(0)
    }

    /// Iterates over all ranked suggestions in order.
    pub fn iter(&self) -> impl Iterator<Item = IntentSuggestion> + '_ {
        self.items[..self.len].iter().flatten().copied()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LearnedAssociation {
    pub(crate) language: LanguageTag,
    pub(crate) token_hash: u64,
    pub(crate) intent: IntentKind,
    pub(crate) count: u16,
}

/// Per-user local probabilistic learning state (stored encrypted inside the user's realm).
///
/// Tracks learned `(language, token -> intent)` selection counts and bounded per-intent *frecency*
/// without ever transmitting queries off-device or leaking synonyms across languages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UserIntentProfile {
    pub(crate) associations: [Option<LearnedAssociation>; MAX_LEARNED_ASSOCIATIONS],
    pub(crate) len: usize,
    pub(crate) frecency: [u16; LOCAL_INTENT_COUNT],
    pub(crate) total_selections: u32,
}

impl UserIntentProfile {
    pub(crate) const MAX_TOKEN_COUNT: u16 = 20;
    pub(crate) const MAX_FRECENCY: u16 = 16;

    /// Creates a fresh empty user profile (cold start relies on curated seeds).
    #[must_use]
    pub const fn new() -> Self {
        Self {
            associations: [None; MAX_LEARNED_ASSOCIATIONS],
            len: 0,
            frecency: [0; LOCAL_INTENT_COUNT],
            total_selections: 0,
        }
    }

    /// Total number of recorded user selections.
    #[must_use]
    pub const fn total_selections(&self) -> u32 {
        self.total_selections
    }

    /// Number of distinct learned `(language, token, intent)` associations.
    #[must_use]
    pub const fn learned_count(&self) -> usize {
        self.len
    }

    /// Number of learned associations belonging to `language`'s primary language subtag.
    #[must_use]
    pub fn associations_for(&self, language: LanguageTag) -> usize {
        self.associations[..self.len]
            .iter()
            .flatten()
            .filter(|assoc| assoc.language.matches_base(language))
            .count()
    }

    /// Records a user's selection under the deterministic English default pack.
    pub fn record_selection(&mut self, query: &str, chosen: IntentKind) {
        self.record_selection_with(&EnglishPack::new(), query, chosen);
    }

    /// Records a user's selection partitioned under `language`.
    pub fn record_selection_for(&mut self, language: LanguageTag, query: &str, chosen: IntentKind) {
        let pack = SystemLanguagePack::for_language(language);
        self.record_selection_with(&pack, query, chosen);
    }

    /// Records a user's selection using `pack`'s tokenization rules, partitioned by `pack.tag()`.
    pub fn record_selection_with<P: LanguagePack>(
        &mut self,
        pack: &P,
        query: &str,
        chosen: IntentKind,
    ) {
        self.total_selections = self.total_selections.saturating_add(1);

        if let Some(idx) = chosen.local_index() {
            // Gentle decay on other intents so old habits never dominate permanently.
            for (i, score) in self.frecency.iter_mut().enumerate() {
                if i == idx {
                    *score = score.saturating_add(2).min(Self::MAX_FRECENCY);
                } else if self.total_selections.is_multiple_of(4) {
                    *score = score.saturating_sub(1);
                }
            }
        }

        let language = pack.tag().base_tag();
        let tokens = pack.tokenize(query);
        for token in tokens.iter() {
            let hash = fnv1a_64(token.as_bytes());
            self.increment_association(language, hash, chosen);
        }
    }

    fn increment_association(
        &mut self,
        language: LanguageTag,
        token_hash: u64,
        intent: IntentKind,
    ) {
        for slot in self.associations[..self.len].iter_mut().flatten() {
            if slot.language.matches_base(language)
                && slot.token_hash == token_hash
                && slot.intent == intent
            {
                slot.count = slot.count.saturating_add(1).min(Self::MAX_TOKEN_COUNT);
                return;
            }
        }
        if self.len < MAX_LEARNED_ASSOCIATIONS {
            self.associations[self.len] = Some(LearnedAssociation {
                language,
                token_hash,
                intent,
                count: 1,
            });
            self.len += 1;
            return;
        }
        // Evict the weakest association when full.
        if let Some((min_idx, _)) = self
            .associations
            .iter()
            .enumerate()
            .min_by_key(|(_, slot)| slot.map_or(0, |a| a.count))
        {
            self.associations[min_idx] = Some(LearnedAssociation {
                language,
                token_hash,
                intent,
                count: 1,
            });
        }
    }

    fn learned_boost(&self, language: LanguageTag, token_hash: u64, intent: IntentKind) -> u32 {
        let mut total = 0u32;
        for assoc in self.associations[..self.len].iter().flatten() {
            if assoc.language.matches_base(language)
                && assoc.token_hash == token_hash
                && assoc.intent == intent
            {
                // Concave scaling: first selection gives strong lift, saturates smoothly.
                total = total.saturating_add(28 + u32::from(assoc.count.min(10)) * 8);
            }
        }
        total
    }

    fn frecency_boost(&self, intent: IntentKind) -> u32 {
        intent
            .local_index()
            .map_or(0, |idx| u32::from(self.frecency[idx]))
    }
}

impl Default for UserIntentProfile {
    fn default() -> Self {
        Self::new()
    }
}

/// LLM-free probabilistic intent engine combining one language-pure [`LanguagePack`] with
/// per-user, per-[`LanguageTag`] online learning.
#[derive(Clone, Copy, Debug)]
pub struct Intents<P = SystemLanguagePack> {
    pack: P,
    profile: UserIntentProfile,
}

impl Intents<SystemLanguagePack> {
    /// Creates a new [`Intents`] with a fresh cold-start [`UserIntentProfile`] in the
    /// deterministic English default language pack.
    #[must_use]
    pub const fn new() -> Self {
        Self::for_language_with_profile(SystemLanguagePack::english(), UserIntentProfile::new())
    }

    /// Creates an [`Intents`] initialized with an existing [`UserIntentProfile`] in English.
    #[must_use]
    pub const fn with_profile(profile: UserIntentProfile) -> Self {
        Self::for_language_with_profile(SystemLanguagePack::english(), profile)
    }

    /// Switches the active OS language pack live without discarding learned user history.
    pub fn set_language(&mut self, language: LanguageTag) {
        self.pack = SystemLanguagePack::for_language(language);
    }
}

impl<P> Intents<P> {
    /// Code-free primary constructor binding a [`LanguagePack`] and [`UserIntentProfile`].
    #[must_use]
    pub const fn for_language_with_profile(pack: P, profile: UserIntentProfile) -> Self {
        Self { pack, profile }
    }

    /// Secondary constructor creating a cold-start [`Intents`] engine for `pack`.
    #[must_use]
    pub const fn for_language(pack: P) -> Self {
        Self::for_language_with_profile(pack, UserIntentProfile::new())
    }

    /// Read-only view of the active [`LanguagePack`].
    #[must_use]
    pub const fn language_pack(&self) -> &P {
        &self.pack
    }

    /// Replaces the active [`LanguagePack`] while preserving the user's partitioned profile.
    pub fn set_language_pack(&mut self, pack: P) {
        self.pack = pack;
    }

    /// Read-only view of the current [`UserIntentProfile`].
    #[must_use]
    pub const fn profile(&self) -> &UserIntentProfile {
        &self.profile
    }
}

impl<P: LanguagePack> Intents<P> {
    /// Active canonical [`LanguageTag`].
    #[must_use]
    pub fn language(&self) -> LanguageTag {
        self.pack.tag()
    }

    /// Records the user's confirmed selection under the active [`LanguagePack`]'s partition.
    pub fn record_selection(&mut self, query: &str, chosen: IntentKind) {
        self.profile
            .record_selection_with(&self.pack, query, chosen);
    }

    /// Classifies `query` and returns up to [`MAX_SUGGESTIONS`] ranked suggestions.
    ///
    /// * Empty query: returns the most relevant quick-start local intents (boosted by frecency).
    /// * High-confidence local match (`>= CONFIDENCE_THRESHOLD`): ranks local intents first,
    ///   keeping [`IntentKind::WebSearch`] one keystroke away at the bottom.
    /// * Low-confidence local match (`< CONFIDENCE_THRESHOLD`): promotes [`IntentKind::WebSearch`]
    ///   to Rank #1 (`Enter`).
    #[must_use]
    pub fn rank(&self, query: &str) -> SuggestionList {
        let trimmed = query.trim();
        let mut out = SuggestionList::empty();

        if trimmed.is_empty() {
            let mut defaults = [
                IntentSuggestion::new(
                    IntentKind::NoteCreate,
                    50,
                    20 + self.profile.frecency_boost(IntentKind::NoteCreate),
                ),
                IntentSuggestion::new(
                    IntentKind::ContentLibrary,
                    50,
                    19 + self.profile.frecency_boost(IntentKind::ContentLibrary),
                ),
                IntentSuggestion::new(
                    IntentKind::SpreadsheetCreate,
                    50,
                    18 + self.profile.frecency_boost(IntentKind::SpreadsheetCreate),
                ),
                IntentSuggestion::new(
                    IntentKind::CalculatorOpen,
                    50,
                    16 + self.profile.frecency_boost(IntentKind::CalculatorOpen),
                ),
                IntentSuggestion::new(
                    IntentKind::SystemSettings,
                    50,
                    14 + self.profile.frecency_boost(IntentKind::SystemSettings),
                ),
                IntentSuggestion::new(
                    IntentKind::BadgerMazeOpen,
                    50,
                    12 + self.profile.frecency_boost(IntentKind::BadgerMazeOpen),
                ),
                IntentSuggestion::new(
                    IntentKind::BomberBadgerOpen,
                    50,
                    11 + self.profile.frecency_boost(IntentKind::BomberBadgerOpen),
                ),
            ];
            sort_suggestions_desc(&mut defaults);
            for item in defaults.into_iter().take(MAX_SUGGESTIONS) {
                out.push(item);
            }
            return out;
        }

        let language = self.pack.tag();
        let tokens = self.pack.tokenize(trimmed);
        let mut local_scores =
            [IntentSuggestion::new(IntentKind::WebSearch, 0, 0); LOCAL_INTENT_COUNT];

        for (idx, intent) in IntentKind::LOCAL.iter().copied().enumerate() {
            let score = self.score_local_intent(intent, &tokens, trimmed);
            let confidence = score_to_confidence(score);
            local_scores[idx] = IntentSuggestion::new(intent, confidence, score);
        }
        sort_suggestions_desc(&mut local_scores);

        // Also check whether the user explicitly trained tokens toward WebSearch in this language.
        let mut web_learned = 0u32;
        for token in tokens.iter() {
            web_learned = web_learned.saturating_add(self.profile.learned_boost(
                language,
                fnv1a_64(token.as_bytes()),
                IntentKind::WebSearch,
            ));
        }

        let best_local = local_scores[0];
        let web_wins =
            best_local.confidence() < CONFIDENCE_THRESHOLD || web_learned > best_local.score();

        if web_wins {
            let web_conf = 100u8.saturating_sub(best_local.confidence() / 2).max(65);
            out.push(IntentSuggestion::new(
                IntentKind::WebSearch,
                web_conf,
                100 + web_learned,
            ));
            for candidate in local_scores {
                if candidate.score() > 0 {
                    out.push(candidate);
                }
            }
        } else {
            let mut added_local = 0usize;
            for candidate in local_scores {
                if candidate.confidence() >= 25 && added_local < MAX_SUGGESTIONS - 1 {
                    out.push(candidate);
                    added_local += 1;
                }
            }
            let web_conf = 100u8.saturating_sub(best_local.confidence()).max(10);
            out.push(IntentSuggestion::new(IntentKind::WebSearch, web_conf, 10));
        }

        out
    }

    fn score_local_intent(&self, intent: IntentKind, tokens: &TokenList, raw_query: &str) -> u32 {
        let language = self.pack.tag();
        let seeds = self.pack.intent_seeds();
        let mut evidence = 0u32;
        let mut matched_tokens = 0u32;

        // Direct arithmetic expression shortcut (e.g., "12 + 34" -> CalculatorOpen).
        if intent == IntentKind::CalculatorOpen && looks_like_math_expr(raw_query) {
            evidence = evidence.saturating_add(85);
            matched_tokens += 1;
        }

        for token in tokens.iter() {
            let mut best_seed_hit = 0u32;
            for seed in seeds {
                if seed.intent() != intent {
                    continue;
                }
                let hit = match_weight(token, seed.word(), seed.weight());
                if hit > best_seed_hit {
                    best_seed_hit = hit;
                }
            }

            let learned = self
                .profile
                .learned_boost(language, fnv1a_64(token.as_bytes()), intent);
            let token_total = best_seed_hit.saturating_add(learned);

            if token_total > 0 {
                evidence = evidence.saturating_add(token_total);
                matched_tokens += 1;
            }
        }

        if matched_tokens == 0 {
            return 0;
        }

        // Mild coverage bonus when multiple query tokens agree on the same intent,
        // plus bounded frecency boost.
        let coverage_bonus = if !tokens.is_empty() {
            (matched_tokens * 12) / (tokens.len() as u32)
        } else {
            0
        };
        evidence
            .saturating_add(coverage_bonus)
            .saturating_add(self.profile.frecency_boost(intent))
    }
}

impl Default for Intents<SystemLanguagePack> {
    fn default() -> Self {
        Self::new()
    }
}

pub(crate) const fn score_to_confidence(score: u32) -> u8 {
    if score >= 110 {
        99
    } else if score == 0 {
        0
    } else {
        ((score * 95) / 110) as u8
    }
}

fn sort_suggestions_desc(items: &mut [IntentSuggestion]) {
    let n = items.len();
    for i in 0..n {
        let mut best = i;
        for j in (i + 1)..n {
            if items[j].score() > items[best].score() {
                best = j;
            }
        }
        items.swap(i, best);
    }
}

fn looks_like_math_expr(text: &str) -> bool {
    let mut has_digit = false;
    let mut has_op = false;
    for ch in text.chars() {
        if ch.is_ascii_digit() {
            has_digit = true;
        } else if matches!(ch, '+' | '-' | '*' | '/' | '=') {
            has_op = true;
        } else if !ch.is_ascii_whitespace() && ch != '(' && ch != ')' && ch != '.' && ch != ',' {
            return false;
        }
    }
    has_digit && has_op
}

pub(crate) fn match_weight(token: &str, seed: &str, base_weight: u32) -> u32 {
    if token == seed {
        return base_weight;
    }
    // Prefix match for live type-ahead (e.g., "tabel" -> "tabelle", "spread" -> "spreadsheet").
    if token.len() >= 3 && seed.starts_with(token) {
        let ratio = ((token.len() as u32) * 90) / (seed.len() as u32);
        return (base_weight * ratio.max(65)) / 100;
    }
    // Typo tolerance via bounded Levenshtein distance.
    let max_dist = if token.len() >= 7 && seed.len() >= 7 {
        2
    } else if token.len() >= 4 && seed.len() >= 4 {
        1
    } else {
        0
    };
    if max_dist > 0 {
        let dist = levenshtein_bounded(token.as_bytes(), seed.as_bytes(), max_dist);
        if dist <= max_dist {
            return (base_weight * 75) / 100;
        }
    }
    0
}

/// Zero-heap bounded Levenshtein edit distance on ASCII-normalized tokens.
fn levenshtein_bounded(a: &[u8], b: &[u8], max_dist: usize) -> usize {
    if a.len().abs_diff(b.len()) > max_dist {
        return max_dist + 1;
    }
    if a.len() > MAX_TOKEN_BYTES || b.len() > MAX_TOKEN_BYTES {
        return max_dist + 1;
    }

    let mut prev = [0usize; MAX_TOKEN_BYTES + 1];
    let mut curr = [0usize; MAX_TOKEN_BYTES + 1];
    for (j, slot) in prev.iter_mut().enumerate().take(b.len() + 1) {
        *slot = j;
    }

    for (i, &ca) in a.iter().enumerate() {
        curr[0] = i + 1;
        let mut row_min = curr[0];
        for (j, &cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            let del = prev[j + 1] + 1;
            let ins = curr[j] + 1;
            let sub = prev[j] + cost;
            let cell = del.min(ins).min(sub);
            curr[j + 1] = cell;
            if cell < row_min {
                row_min = cell;
            }
        }
        if row_min > max_dist {
            return max_dist + 1;
        }
        prev[..=b.len()].copy_from_slice(&curr[..=b.len()]);
    }
    prev[b.len()]
}

#[derive(Clone, Copy)]
pub(crate) struct TokenBuf {
    bytes: [u8; MAX_TOKEN_BYTES],
    pub(crate) len: usize,
}

impl TokenBuf {
    pub(crate) const fn empty() -> Self {
        Self {
            bytes: [0; MAX_TOKEN_BYTES],
            len: 0,
        }
    }

    pub(crate) fn push_byte(&mut self, b: u8) {
        if self.len < MAX_TOKEN_BYTES {
            self.bytes[self.len] = b;
            self.len += 1;
        }
    }

    pub(crate) fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }
}

/// Bounded zero-heap sequence of normalized query tokens produced by a [`QueryTokens`] stack.
pub struct TokenList {
    items: [TokenBuf; MAX_QUERY_TOKENS],
    len: usize,
}

impl TokenList {
    pub(crate) const fn empty() -> Self {
        Self {
            items: [TokenBuf::empty(); MAX_QUERY_TOKENS],
            len: 0,
        }
    }

    pub(crate) fn push(&mut self, tok: TokenBuf) {
        if self.len < MAX_QUERY_TOKENS && tok.len > 0 {
            self.items[self.len] = tok;
            self.len += 1;
        }
    }

    /// Number of tokens in this list.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` when zero tokens were extracted.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Iterates over normalized token string slices.
    pub fn iter(&self) -> impl Iterator<Item = &str> {
        self.items[..self.len].iter().map(TokenBuf::as_str)
    }

    pub(crate) fn raw_items(&self) -> impl Iterator<Item = TokenBuf> + '_ {
        self.items[..self.len].iter().copied()
    }
}

const fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut i = 0;
    while i < bytes.len() {
        hash ^= bytes[i] as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
        i += 1;
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_language_pure_english_and_german_spreadsheet_queries_on_day_one() {
        let en_engine = Intents::new();
        let en = en_engine.rank("create a new spreadsheet");
        assert_eq!(en.top().unwrap().intent(), IntentKind::SpreadsheetCreate);
        assert!(en.top().unwrap().confidence() >= CONFIDENCE_THRESHOLD);

        let de_engine = Intents::for_language(GermanPack::new());
        let de = de_engine.rank("möchte neue tabelle erstellen");
        assert_eq!(de.top().unwrap().intent(), IntentKind::SpreadsheetCreate);
        assert!(de.top().unwrap().confidence() >= CONFIDENCE_THRESHOLD);
    }

    #[test]
    fn falls_back_to_web_search_for_pancake_recipe() {
        let engine = Intents::for_language(GermanPack::new());
        let results = engine.rank("Rezept Pfannkuchen");
        assert_eq!(results.top().unwrap().intent(), IntentKind::WebSearch);
    }

    #[test]
    fn tolerates_beginner_typos_and_prefixes_in_active_language() {
        let de_engine = Intents::for_language(GermanPack::new());
        let typo = de_engine.rank("neue tabele erstelen");
        assert_eq!(typo.top().unwrap().intent(), IntentKind::SpreadsheetCreate);

        let en_engine = Intents::new();
        let prefix = en_engine.rank("spread");
        assert_eq!(
            prefix.top().unwrap().intent(),
            IntentKind::SpreadsheetCreate
        );
    }

    #[test]
    fn eliminates_cross_language_false_friends_and_partitions_learned_synonyms() {
        // False friend: "brief history" in EN must NOT trigger NoteCreate (German "Brief").
        let en_engine = Intents::new();
        assert_eq!(
            en_engine.rank("brief history").top().unwrap().intent(),
            IntentKind::WebSearch
        );

        // Meanwhile in DE, "brief schreiben" triggers NoteCreate.
        let de_engine = Intents::for_language(GermanPack::new());
        assert_eq!(
            de_engine.rank("brief schreiben").top().unwrap().intent(),
            IntentKind::NoteCreate
        );

        // Stopwords are strictly language-pure: "die" is preserved in EN, filtered in DE.
        let en_tokens = PackTokens::new(&EnglishPack::new()).tokens("the die cast");
        assert!(en_tokens.iter().any(|t| t == "die"));
        assert!(!en_tokens.iter().any(|t| t == "the"));

        let de_tokens = PackTokens::new(&GermanPack::new()).tokens("die the kiste");
        assert!(!de_tokens.iter().any(|t| t == "die"));
        assert!(de_tokens.iter().any(|t| t == "the"));

        // Learned synonym in DE does not poison EN after a live language switch.
        let mut engine = Intents::for_language(SystemLanguagePack::german());
        engine.record_selection("monatsabrechnung", IntentKind::SpreadsheetCreate);
        engine.record_selection("monatsabrechnung", IntentKind::SpreadsheetCreate);
        assert_eq!(
            engine.rank("monatsabrechnung").top().unwrap().intent(),
            IntentKind::SpreadsheetCreate
        );

        engine.set_language(LanguageTag::EN);
        assert_eq!(
            engine.rank("monatsabrechnung").top().unwrap().intent(),
            IntentKind::WebSearch
        );
        // Switching back to DE restores the German learned synonym immediately.
        engine.set_language(LanguageTag::DE_DE);
        assert_eq!(
            engine.rank("monatsabrechnung").top().unwrap().intent(),
            IntentKind::SpreadsheetCreate
        );
    }

    #[test]
    fn fallback_language_pack_and_fake_pack_compose_cleanly_in_eo_style() {
        const FR_SEEDS: &[SeedEntry] = &[SeedEntry::new(IntentKind::NoteCreate, "cahier", 72)];
        let fake_fr = FakeLanguagePack::new(
            LanguageTag::FR,
            FR_SEEDS,
            &["le", "la"],
            false,
            Some((StandardVerb::Undo, VerbText::new("Annuler", "annuler"))),
        );
        let composed = FallbackLanguagePack::new(fake_fr, EnglishPack::new());

        // French custom seed and verb override take precedence.
        let engine = Intents::for_language(composed);
        assert_eq!(
            engine.rank("le cahier").top().unwrap().intent(),
            IntentKind::NoteCreate
        );
        assert_eq!(composed.verb_text(StandardVerb::Undo).label(), "Annuler");
        // Missing verb falls back deterministically to EnglishPack.
        assert_eq!(composed.verb_text(StandardVerb::Redo).label(), "Redo");
    }

    #[test]
    fn learns_custom_user_vocabulary_without_llm() {
        let mut engine = Intents::new();

        // Unknown personal word initially falls back to Web Search.
        assert_eq!(
            engine.rank("quarterlyledger").top().unwrap().intent(),
            IntentKind::WebSearch
        );

        // User selects SpreadsheetCreate twice for their personal term.
        engine.record_selection("quarterlyledger", IntentKind::SpreadsheetCreate);
        engine.record_selection("quarterlyledger", IntentKind::SpreadsheetCreate);

        // Now the probabilistic engine predicts SpreadsheetCreate directly.
        let after = engine.rank("quarterlyledger");
        assert_eq!(after.top().unwrap().intent(), IntentKind::SpreadsheetCreate);
    }

    #[test]
    fn detects_inline_math_for_calculator() {
        let engine = Intents::new();
        let res = engine.rank("42 * 13");
        assert_eq!(res.top().unwrap().intent(), IntentKind::CalculatorOpen);
    }

    #[test]
    fn empty_query_includes_content_library_and_respects_frecency() {
        let mut engine = Intents::for_language(GermanPack::new());
        let cold = engine.rank("");
        assert_eq!(cold.len(), MAX_SUGGESTIONS);
        assert_eq!(cold.get(0).unwrap().intent(), IntentKind::NoteCreate);
        assert_eq!(cold.get(1).unwrap().intent(), IntentKind::ContentLibrary);
        assert_eq!(cold.get(2).unwrap().intent(), IntentKind::SpreadsheetCreate);
        assert_eq!(cold.get(3).unwrap().intent(), IntentKind::CalculatorOpen);

        // Frequently selecting SystemSettings promotes it into the top 4 starter suggestions.
        for _ in 0..4 {
            engine.record_selection("einstellungen", IntentKind::SystemSettings);
        }
        let warm = engine.rank("");
        assert!(warm
            .iter()
            .any(|s| s.intent() == IntentKind::SystemSettings));
    }

    #[test]
    fn isolated_web_broker_returns_structured_pancake_results() {
        let broker = FakeWebSearch::new();
        let res = broker.search("Rezept Pfannkuchen");
        assert_eq!(res.len(), 3);
        assert!(res.iter().next().unwrap().title().contains("Pfannkuchen"));
    }
}
