//! Polymorphic [`IntentLookup`] contract and composable Elegant Objects decorators:
//! - [`OpenTaskLookup`]: surfaces already-open tasks (`Switch to: …`) at the top of
//!   suggestions whenever the query matches an active task title.
//! - [`ManifestLookup`]: merges declarative app intents and seed phrases (loaded from
//!   `bundle/intent.manifest`) into live type-ahead suggestions.
//! - [`OfflineOnlyLookup`]: enforces strict air-gapped operation by stripping
//!   [`IntentKind::WebSearch`] proposals.

use core::cell::Cell;
use core::fmt::{self, Write as _};

use badger_storage::{
    ContentCatalog, ContentHash, ContentKind, ContentRecord, ContentTag, ContentTitle,
    DEFAULT_MAX_CATALOG_RECORDS,
};

use crate::language::{
    AsciiTokens, CommandVocabulary, EnglishPack, LanguagePack, QueryTokens, SystemLanguagePack,
    UmlautFoldedTokens, VerbText,
};
use crate::prompt::{
    CalcCommand, PromptCommandKind, PromptGrammar, RenameCommand, SearchCommand, TagCommand,
    WebCommand,
};
use crate::web::FixedStr;
use crate::{
    match_weight, score_to_confidence, IntentKind, Intents, CONFIDENCE_THRESHOLD, MAX_SUGGESTIONS,
    MAX_TOKEN_BYTES,
};

/// Maximum UTF-8 byte length of an open task title or manifest app label.
pub const MAX_PROPOSAL_TITLE_BYTES: usize = 48;

/// Maximum UTF-8 byte length of a formatted suggestion label (`"Switch to: "` + title).
pub const MAX_PROPOSAL_LABEL_BYTES: usize = 64;

/// Maximum seed phrases per [`ManifestIntentEntry`].
pub const MAX_ENTRY_SEEDS: usize = 8;

/// Default maximum open tasks tracked by [`OpenTaskLookup`].
pub const DEFAULT_MAX_OPEN_TASKS: usize = 16;

/// Default maximum manifest entries tracked by [`ManifestLookup`].
pub const DEFAULT_MAX_MANIFEST_ENTRIES: usize = 16;

/// Minimum score required for an open task title match to surface at the top of suggestions.
const OPEN_TASK_MIN_SCORE: u32 = 45;

/// Minimum score required for a one-shot quick system action to surface at the top of suggestions.
const QUICK_ACTION_MIN_SCORE: u32 = 50;

/// Trivial one-shot system action executed without stealing focus from the active task
/// (ADR-005 focus-preservation exception).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum QuickAction {
    /// Toggle between Calm Light and Calm Dark appearance.
    ToggleDarkMode,
    /// Increase audio volume by one step.
    VolumeUp,
    /// Decrease audio volume by one step.
    VolumeDown,
    /// Toggle audio mute state.
    ToggleMute,
    /// Increase display brightness by one step.
    BrightnessUp,
    /// Decrease display brightness by one step.
    BrightnessDown,
}

impl QuickAction {
    /// All supported one-shot quick system actions in canonical order.
    pub const ALL: [Self; 6] = [
        Self::ToggleDarkMode,
        Self::VolumeUp,
        Self::VolumeDown,
        Self::ToggleMute,
        Self::BrightnessUp,
        Self::BrightnessDown,
    ];

    /// Human-readable label shown in the Central Intent Surface (English default).
    #[must_use]
    pub fn label(self) -> &'static str {
        self.label_for(&EnglishPack::new())
    }

    /// Localized action label supplied by `pack`.
    #[must_use]
    pub fn label_for<P: LanguagePack>(self, pack: &P) -> &'static str {
        pack.quick_action_vocab(self).label()
    }

    /// Brief non-intrusive default confirmation shown without stealing focus (English default).
    #[must_use]
    pub fn default_confirmation(self) -> &'static str {
        self.confirmation_for(&EnglishPack::new())
    }

    /// Localized brief confirmation supplied by `pack`.
    #[must_use]
    pub fn confirmation_for<P: LanguagePack>(self, pack: &P) -> &'static str {
        pack.quick_action_vocab(self).confirmation()
    }

    /// Scores how well `tokens` match this quick action's language-pure phrases and seeds from `pack`.
    #[must_use]
    fn score_in<P: LanguagePack>(self, tokens: &crate::TokenList, pack: &P) -> u32 {
        let vocab = pack.quick_action_vocab(self);
        let mut total = 0u32;
        for &(first, second) in vocab.phrases() {
            let has_first = tokens.iter().any(|tok| match_weight(tok, first, 80) >= 40);
            let has_second = tokens.iter().any(|tok| match_weight(tok, second, 80) >= 40);
            if has_first && has_second {
                total = total.saturating_add(110);
            }
        }
        for tok in tokens.iter() {
            let mut best = 0u32;
            for &seed in vocab.seeds() {
                let w = match_weight(tok, seed, 80);
                if w > best {
                    best = w;
                }
            }
            total = total.saturating_add(best);
        }
        total
    }
}

/// Immutable reference to an already-open workspace task used for open-task switching.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpenTaskRef {
    task_id: u16,
    title: FixedStr<MAX_PROPOSAL_TITLE_BYTES>,
    needs_attention: bool,
}

impl OpenTaskRef {
    /// Code-free primary constructor from a pre-bounded [`FixedStr`].
    #[must_use]
    pub const fn from_fixed(
        task_id: u16,
        title: FixedStr<MAX_PROPOSAL_TITLE_BYTES>,
        needs_attention: bool,
    ) -> Self {
        Self {
            task_id,
            title,
            needs_attention,
        }
    }

    /// Secondary constructor copying and truncating `title` without heap allocation.
    #[must_use]
    pub fn new(task_id: u16, title: &str, needs_attention: bool) -> Self {
        Self::from_fixed(
            task_id,
            FixedStr::from_str_truncating(title),
            needs_attention,
        )
    }

    /// Opaque numeric identifier of the open task.
    #[must_use]
    pub const fn task_id(self) -> u16 {
        self.task_id
    }

    /// Display title of the open task.
    #[must_use]
    pub fn title(&self) -> &str {
        self.title.as_str()
    }

    /// Raw fixed-capacity title buffer.
    #[must_use]
    pub const fn title_fixed(self) -> FixedStr<MAX_PROPOSAL_TITLE_BYTES> {
        self.title
    }

    /// Whether the task currently needs attention (`Error` or `PendingInput`).
    #[must_use]
    pub const fn needs_attention(self) -> bool {
        self.needs_attention
    }
}

/// Declarative app intent + seed phrases supplied by `badger-loader`'s `IntentManifest`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ManifestIntentEntry {
    app_id: u32,
    intent: IntentKind,
    label: FixedStr<MAX_PROPOSAL_TITLE_BYTES>,
    seeds: [FixedStr<MAX_TOKEN_BYTES>; MAX_ENTRY_SEEDS],
    seed_len: usize,
}

impl ManifestIntentEntry {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn from_parts(
        app_id: u32,
        intent: IntentKind,
        label: FixedStr<MAX_PROPOSAL_TITLE_BYTES>,
        seeds: [FixedStr<MAX_TOKEN_BYTES>; MAX_ENTRY_SEEDS],
        seed_len: usize,
    ) -> Self {
        Self {
            app_id,
            intent,
            label,
            seeds,
            seed_len,
        }
    }

    /// Secondary constructor building an entry from string slices (zero-heap).
    #[must_use]
    pub fn new(app_id: u32, intent: IntentKind, label: &str, seed_words: &[&str]) -> Self {
        let mut seeds = [FixedStr::empty(); MAX_ENTRY_SEEDS];
        let mut seed_len = 0usize;
        for word in seed_words {
            if seed_len >= MAX_ENTRY_SEEDS {
                break;
            }
            let trimmed = word.trim();
            if !trimmed.is_empty() {
                seeds[seed_len] = FixedStr::from_str_truncating(trimmed);
                seed_len += 1;
            }
        }
        Self::from_parts(
            app_id,
            intent,
            FixedStr::from_str_truncating(label),
            seeds,
            seed_len,
        )
    }

    /// Owning sandboxed application identifier.
    #[must_use]
    pub const fn app_id(self) -> u32 {
        self.app_id
    }

    /// Semantic [`IntentKind`] handled by this application.
    #[must_use]
    pub const fn intent(self) -> IntentKind {
        self.intent
    }

    /// Human-readable application label shown in the Intent Surface.
    #[must_use]
    pub fn label(&self) -> &str {
        self.label.as_str()
    }

    /// Iterates over the declared seed phrases.
    pub fn seeds(&self) -> impl Iterator<Item = &str> {
        self.seeds[..self.seed_len].iter().map(FixedStr::as_str)
    }
}

/// Immutable 1-line inline answer produced by an isolated app domain for a user query.
///
/// The trusted Intent Surface renders `summary` directly inside the search dropdown without
/// embedding any app-specific domain logic. If the user confirms (`Enter`), the desktop escalates
/// to the app bound to `intent` with the app-validated `payload` (never raw untrusted search text).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InlineAnswer {
    intent: IntentKind,
    summary: FixedStr<MAX_PROPOSAL_LABEL_BYTES>,
    payload: FixedStr<MAX_PROPOSAL_TITLE_BYTES>,
}

impl InlineAnswer {
    /// Code-free primary constructor from pre-bounded [`FixedStr`] buffers.
    #[must_use]
    pub const fn from_fixed(
        intent: IntentKind,
        summary: FixedStr<MAX_PROPOSAL_LABEL_BYTES>,
        payload: FixedStr<MAX_PROPOSAL_TITLE_BYTES>,
    ) -> Self {
        Self {
            intent,
            summary,
            payload,
        }
    }

    /// Secondary constructor building an [`InlineAnswer`] from string slices (zero-heap).
    #[must_use]
    pub fn new(intent: IntentKind, summary: &str, payload: &str) -> Self {
        Self::from_fixed(
            intent,
            FixedStr::from_str_truncating(summary),
            FixedStr::from_str_truncating(payload),
        )
    }

    /// Semantic [`IntentKind`] of the app that produced this answer and handles escalation.
    #[must_use]
    pub const fn intent(self) -> IntentKind {
        self.intent
    }

    /// Compact 1-line answer text shown directly in the Intent Surface.
    #[must_use]
    pub fn summary(&self) -> &str {
        self.summary.as_str()
    }

    /// Pre-bounded summary buffer.
    #[must_use]
    pub const fn summary_fixed(self) -> FixedStr<MAX_PROPOSAL_LABEL_BYTES> {
        self.summary
    }

    /// App-validated escalation payload passed when the user opens the full task.
    #[must_use]
    pub fn payload(&self) -> &str {
        self.payload.as_str()
    }
}

/// Polymorphic contract for an isolated app domain offering a compact 1-line [`InlineAnswer`]
/// without embedding domain logic inside the trusted OS Intent Surface.
pub trait InlineAnswerSource {
    /// Returns an [`InlineAnswer`] when this app domain can answer `query` inline.
    fn answer(&self, query: &str) -> Option<InlineAnswer>;
}

impl<S: InlineAnswerSource + ?Sized> InlineAnswerSource for &S {
    fn answer(&self, query: &str) -> Option<InlineAnswer> {
        (**self).answer(query)
    }
}

/// Composable [`InlineAnswerSource`] decorator trying `primary` first and falling back to
/// `fallback`, enabling multiple isolated app responders to stack without arrays or `Vec`.
#[derive(Clone, Copy, Debug)]
pub struct ChainedInlineSource<A, B> {
    primary: A,
    fallback: B,
}

impl<A, B> ChainedInlineSource<A, B> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(primary: A, fallback: B) -> Self {
        Self { primary, fallback }
    }
}

impl<A: InlineAnswerSource, B: InlineAnswerSource> InlineAnswerSource
    for ChainedInlineSource<A, B>
{
    fn answer(&self, query: &str) -> Option<InlineAnswer> {
        self.primary
            .answer(query)
            .or_else(|| self.fallback.answer(query))
    }
}

/// Composable [`InlineAnswerSource`] decorator matching a leading case-insensitive trigger word
/// followed by whitespace or `:` (e.g. `"calc 42"`, `"time: tokyo"`) and delegating the stripped
/// remainder to `origin`.
#[derive(Clone, Copy, Debug)]
pub struct PrefixedInlineSource<S> {
    origin: S,
    triggers: &'static [&'static str],
}

impl<S> PrefixedInlineSource<S> {
    /// Code-free primary constructor binding `origin` and its static `triggers`.
    #[must_use]
    pub const fn new(origin: S, triggers: &'static [&'static str]) -> Self {
        Self { origin, triggers }
    }

    fn strip_trigger<'a>(&self, query: &'a str) -> Option<&'a str> {
        let trimmed = query.trim();
        let tb = trimmed.as_bytes();
        for &word in self.triggers {
            let wb = word.as_bytes();
            if tb.len() <= wb.len() || !tb[..wb.len()].eq_ignore_ascii_case(wb) {
                continue;
            }
            let sep = tb[wb.len()];
            if sep.is_ascii_whitespace() || sep == b':' {
                let rest = trimmed[wb.len() + 1..].trim();
                if !rest.is_empty() {
                    return Some(rest);
                }
            }
        }
        None
    }
}

impl<S: InlineAnswerSource> InlineAnswerSource for PrefixedInlineSource<S> {
    fn answer(&self, query: &str) -> Option<InlineAnswer> {
        let stripped = self.strip_trigger(query)?;
        self.origin.answer(stripped)
    }
}

/// Maximum UTF-8 bytes retained for a shortcut badge rendered alongside an app command proposal.
pub const MAX_SHORTCUT_BADGE_BYTES: usize = 16;

/// Maximum app-command hits buffered per [`AppCommandLookup::resolve`] call.
const MAX_APP_COMMAND_HITS: usize = 16;

/// Semantic OS-standard desktop & editor action verbs whose localized labels and search
/// vocabularies are provided centrally by the active [`LanguagePack`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StandardVerb {
    Undo,
    Redo,
    Copy,
    Cut,
    Paste,
    Bold,
    Italic,
    Heading,
    List,
    ZoomIn,
    ZoomOut,
    LineStart,
    LineEnd,
    DocStart,
    DocEnd,
    PrevWord,
    NextWord,
    MoveLineUp,
    MoveLineDown,
    NextDiagnostic,
    ToggleMode,
    Save,
    PreviousVersion,
}

/// Text source for an [`AppCommandSpec`]: either a semantic OS [`StandardVerb`] resolved through
/// the active [`LanguagePack`], or app-specific custom text for domain-unique commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandText {
    /// OS-standard verb localized automatically by the active [`LanguagePack`].
    Verb(StandardVerb),
    /// App-specific custom command label and search keywords.
    Custom {
        label: &'static str,
        keywords: &'static str,
    },
}

/// Immutable specification of one executable app command discoverable through Intent Search,
/// pairing an opaque `AppInput::Action` identifier with either an OS [`StandardVerb`] or custom
/// search vocabulary and a right-aligned shortcut legend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AppCommandSpec {
    action_id: u16,
    text: CommandText,
    shortcut: &'static str,
}

impl AppCommandSpec {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn from_parts(action_id: u16, text: CommandText, shortcut: &'static str) -> Self {
        Self {
            action_id,
            text,
            shortcut,
        }
    }

    /// Secondary constructor binding an opaque `action_id` to an OS [`StandardVerb`].
    #[must_use]
    pub const fn verb(action_id: u16, verb: StandardVerb, shortcut: &'static str) -> Self {
        Self::from_parts(action_id, CommandText::Verb(verb), shortcut)
    }

    /// Secondary constructor binding an opaque `action_id` to app-specific custom text.
    #[must_use]
    pub const fn custom(
        action_id: u16,
        label: &'static str,
        keywords: &'static str,
        shortcut: &'static str,
    ) -> Self {
        Self::from_parts(action_id, CommandText::Custom { label, keywords }, shortcut)
    }

    /// Secondary constructor alias for custom app commands.
    #[must_use]
    pub const fn new(
        action_id: u16,
        label: &'static str,
        keywords: &'static str,
        shortcut: &'static str,
    ) -> Self {
        Self::custom(action_id, label, keywords, shortcut)
    }

    /// Opaque app-internal action identifier delivered via `AppInput::Action`.
    #[must_use]
    pub const fn action_id(self) -> u16 {
        self.action_id
    }

    /// Declarative text specification (`StandardVerb` or custom text).
    #[must_use]
    pub const fn text(self) -> CommandText {
        self.text
    }

    /// Resolves localized `(label, keywords)` using `pack`.
    #[must_use]
    pub fn resolve_text<P: LanguagePack>(self, pack: &P) -> VerbText {
        match self.text {
            CommandText::Verb(verb) => pack.verb_text(verb),
            CommandText::Custom { label, keywords } => VerbText::new(label, keywords),
        }
    }

    /// Human-readable command label in the English default language pack.
    #[must_use]
    pub fn label(self) -> &'static str {
        self.resolve_text(&EnglishPack::new()).label()
    }

    /// Right-aligned shortcut legend (e.g. `"U"`, `"SHIFT+W"`).
    #[must_use]
    pub const fn shortcut(self) -> &'static str {
        self.shortcut
    }

    /// Evaluates how well this command matches `query` under `pack`, returning a localized
    /// [`RankedProposal`] for `task_id` when confidence reaches [`CONFIDENCE_THRESHOLD`]
    /// (Tell, Don't Ask).
    #[must_use]
    pub fn match_proposal_in<P: LanguagePack>(
        self,
        task_id: u16,
        query: &str,
        pack: &P,
    ) -> Option<RankedProposal> {
        let query_tokens = pack.tokenize(query);
        if query_tokens.is_empty() {
            return None;
        }
        let resolved = self.resolve_text(pack);
        let label_tokens = pack.tokenize(resolved.label());
        let keyword_tokens = pack.tokenize(resolved.keywords());
        let mut evidence = 0u32;
        let mut matched = 0u32;

        for qtok in query_tokens.iter() {
            let mut best = 0u32;
            for ltok in label_tokens.iter() {
                best = best.max(match_weight(qtok, ltok, 96));
            }
            for ktok in keyword_tokens.iter() {
                best = best.max(match_weight(qtok, ktok, 90));
            }
            if best > 0 {
                evidence = evidence.saturating_add(best);
                matched += 1;
            }
        }
        if matched == 0 {
            return None;
        }
        let coverage = (matched * 18) / (query_tokens.len() as u32);
        let score = evidence.saturating_add(coverage);
        let conf = score_to_confidence(score);
        if conf < CONFIDENCE_THRESHOLD {
            return None;
        }
        Some(RankedProposal::new(
            ResolvedAction::AppCommand {
                task_id,
                action_id: self.action_id,
                label: FixedStr::from_str_truncating(resolved.label()),
                shortcut: FixedStr::from_str_truncating(self.shortcut),
            },
            conf,
            score,
        ))
    }

    /// Evaluates how well this command matches `query` in the English default language pack.
    #[must_use]
    pub fn match_proposal(self, task_id: u16, query: &str) -> Option<RankedProposal> {
        self.match_proposal_in(task_id, query, &EnglishPack::new())
    }
}

/// Algebraic target of an OS-wide content metadata command (`title` / `tag`): either an already
/// persisted catalog object or an open unsaved document draft materialized atomically upon
/// confirmation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ContentTarget {
    /// Persisted content-addressed object present in [`ContentCatalog`].
    Saved(ContentHash),
    /// Open unsaved document task (`TaskId::raw()`) saved atomically before applying metadata.
    Draft(u16),
}

impl ContentTarget {
    /// Resolves this target against `catalog`: returns `None` when a [`Self::Saved`] hash is
    /// absent from `catalog`, `Some(Some(record))` when cataloged, or `Some(None)` for an unsaved
    /// [`Self::Draft`] (Tell, Don't Ask).
    #[must_use]
    pub fn resolve_record<const MAX_RECORDS: usize>(
        self,
        catalog: &ContentCatalog<MAX_RECORDS>,
    ) -> Option<Option<&ContentRecord>> {
        match self {
            Self::Saved(hash) => catalog.get(hash).map(Some),
            Self::Draft(_) => Some(None),
        }
    }
}

/// Immutable algebraic description of a tag mutation on a cataloged content object
/// (eliminating `add: bool` flags while supporting atomic in-place tag replacement).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TagEdit {
    /// Attach `tag` to the target object.
    Attach(ContentTag),
    /// Detach `tag` from the target object.
    Detach(ContentTag),
    /// Atomically replace `from` with `to` in insertion order.
    Replace { from: ContentTag, to: ContentTag },
}

/// Action proposed by an [`IntentLookup`] for a user query.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResolvedAction {
    /// Execute a core built-in [`IntentKind`].
    BuiltIn(IntentKind),
    /// Focus an already-open workspace task (`Switch to: <title>`).
    SwitchTask {
        /// Opaque task identifier (`TaskId::raw()`).
        task_id: u16,
        /// Display title of the open task.
        title: FixedStr<MAX_PROPOSAL_TITLE_BYTES>,
    },
    /// Launch a sandboxed application declared via an `IntentManifest`.
    LaunchApp {
        /// Application identifier (`AppId::raw()`).
        app_id: u32,
        /// Semantic [`IntentKind`] handled by the app.
        intent: IntentKind,
        /// Display label declared by the app's manifest.
        label: FixedStr<MAX_PROPOSAL_TITLE_BYTES>,
    },
    /// Open a content-addressed object or project found by title/tags (no folder paths).
    OpenContent {
        /// SHA-256 content address of the object or project root.
        hash: ContentHash,
        /// Semantic object kind (`Note`, `Spreadsheet`, `Photo`, `Project`, `Document`).
        kind: ContentKind,
        /// Display title of the indexed object.
        title: FixedStr<MAX_PROPOSAL_TITLE_BYTES>,
    },
    /// Trivial one-shot system action executed without stealing focus (ADR-005).
    QuickSystem(QuickAction),
    /// Compact 1-line inline answer computed by an isolated app domain, optionally escalating
    /// to that app's full task on confirmation.
    InlineAnswer(InlineAnswer),
    /// Executable command belonging to a focused app task, carrying its shortcut badge.
    AppCommand {
        /// Opaque task identifier (`TaskId::raw()`).
        task_id: u16,
        /// Opaque app-internal action identifier delivered via `AppInput::Action`.
        action_id: u16,
        /// Human-readable command label (e.g. `"Undo"`).
        label: FixedStr<MAX_PROPOSAL_TITLE_BYTES>,
        /// Right-aligned shortcut badge (e.g. `"U"`, `"SHIFT+W"`).
        shortcut: FixedStr<MAX_SHORTCUT_BADGE_BYTES>,
    },
    /// OS-wide filetype-agnostic tag mutation on a saved content-addressed object or unsaved
    /// focused document draft (`Note`, `Spreadsheet`, `Photo`, `Project`, `Document`) without
    /// stealing focus.
    TagContent {
        /// Persisted object or unsaved focused draft target.
        target: ContentTarget,
        /// Validated tag edit (`Attach`, `Detach`, or atomic `Replace`).
        edit: TagEdit,
    },
    /// OS-wide filetype-agnostic display title pinning on a saved content-addressed object or
    /// unsaved focused document draft without stealing focus.
    RenameContent {
        /// Persisted object or unsaved focused draft target.
        target: ContentTarget,
        /// Validated user-chosen [`ContentTitle`] to pin on the object.
        title: ContentTitle,
    },
    /// Explicit or self-teaching isolated web search carrying the cleaned query string
    /// (displayed as `web <query>`).
    WebQuery(FixedStr<MAX_PROPOSAL_TITLE_BYTES>),
    /// Self-teaching local full-text search proposal prefilling `search <query>` / `suche <query>`.
    SearchFiles(FixedStr<MAX_PROPOSAL_TITLE_BYTES>),
}

impl ResolvedAction {
    /// Short category badge shown alongside the proposal.
    #[must_use]
    pub const fn category(self) -> &'static str {
        match self {
            Self::BuiltIn(kind) => kind.category(),
            Self::SwitchTask { .. } => "Open Task",
            Self::LaunchApp { .. } => "Installed App",
            Self::OpenContent { kind, .. } => kind.label(),
            Self::QuickSystem(_) => "Quick Action",
            Self::InlineAnswer(_) => "Instant Answer",
            Self::AppCommand { .. } => "App Command",
            Self::TagContent { .. } => "Tag",
            Self::RenameContent { .. } => "Title",
            Self::WebQuery(_) => "Web Search",
            Self::SearchFiles(_) => "Local Files",
        }
    }

    /// Optional shortcut badge associated with this proposal (e.g. `"U"` for an app command).
    #[must_use]
    pub fn shortcut_badge(&self) -> Option<&str> {
        match self {
            Self::AppCommand { shortcut, .. } if !shortcut.as_str().is_empty() => {
                Some(shortcut.as_str())
            }
            _ => None,
        }
    }

    /// Returns `true` when this proposal triggers an isolated external web search.
    #[must_use]
    pub const fn is_web(self) -> bool {
        match self {
            Self::BuiltIn(IntentKind::WebSearch) | Self::WebQuery(_) => true,
            Self::InlineAnswer(answer) => matches!(answer.intent(), IntentKind::WebSearch),
            _ => false,
        }
    }

    /// Formats the localized human-readable label using `pack` into a stack-allocated [`FixedStr`].
    #[must_use]
    pub fn label_for<P: LanguagePack>(self, pack: &P) -> FixedStr<MAX_PROPOSAL_LABEL_BYTES> {
        let prefixes = pack.proposal_prefixes();
        let vocab = pack.command_vocabulary();
        match self {
            Self::BuiltIn(kind) => FixedStr::from_str_truncating(pack.intent_label(kind)),
            Self::SwitchTask { title, .. } => {
                let mut writer = FixedOutput::<MAX_PROPOSAL_LABEL_BYTES>::new();
                let _ = write!(writer, "{}: {}", prefixes.switch_to(), title.as_str());
                writer.finish()
            }
            Self::LaunchApp { label, .. } => {
                let mut writer = FixedOutput::<MAX_PROPOSAL_LABEL_BYTES>::new();
                let _ = write!(writer, "{}: {}", prefixes.launch(), label.as_str());
                writer.finish()
            }
            Self::OpenContent { title, .. } => {
                let mut writer = FixedOutput::<MAX_PROPOSAL_LABEL_BYTES>::new();
                let _ = write!(writer, "{}: {}", prefixes.open(), title.as_str());
                writer.finish()
            }
            Self::QuickSystem(action) => FixedStr::from_str_truncating(action.label_for(pack)),
            Self::InlineAnswer(answer) => {
                if answer.intent() == IntentKind::CalculatorOpen && !answer.payload().is_empty() {
                    let mut writer = FixedOutput::<MAX_PROPOSAL_LABEL_BYTES>::new();
                    let _ = write!(
                        writer,
                        "{} {} {}",
                        vocab.display_token(PromptCommandKind::Calc),
                        answer.payload(),
                        answer.summary()
                    );
                    writer.finish()
                } else {
                    answer.summary_fixed()
                }
            }
            Self::AppCommand { label, .. } => FixedStr::from_str_truncating(label.as_str()),
            Self::TagContent { edit, .. } => {
                let mut writer = FixedOutput::<MAX_PROPOSAL_LABEL_BYTES>::new();
                match edit {
                    TagEdit::Attach(tag) => {
                        let _ = write!(writer, "{}: #{}", prefixes.tag_add(), tag.as_str());
                    }
                    TagEdit::Detach(tag) => {
                        let _ = write!(writer, "{}: #{}", prefixes.tag_remove(), tag.as_str());
                    }
                    TagEdit::Replace { from, to } => {
                        let _ = write!(
                            writer,
                            "{}: #{} -> #{}",
                            prefixes.tag_replace(),
                            from.as_str(),
                            to.as_str()
                        );
                    }
                }
                writer.finish()
            }
            Self::RenameContent { title, .. } => {
                let mut writer = FixedOutput::<MAX_PROPOSAL_LABEL_BYTES>::new();
                let _ = write!(writer, "{}: {}", prefixes.rename(), title.as_str());
                writer.finish()
            }
            Self::WebQuery(query) => {
                if query.as_str().is_empty() {
                    FixedStr::from_str_truncating(pack.intent_label(IntentKind::WebSearch))
                } else {
                    let mut writer = FixedOutput::<MAX_PROPOSAL_LABEL_BYTES>::new();
                    let _ = write!(
                        writer,
                        "{} {}",
                        vocab.display_token(PromptCommandKind::Web),
                        query.as_str()
                    );
                    writer.finish()
                }
            }
            Self::SearchFiles(query) => {
                let mut writer = FixedOutput::<MAX_PROPOSAL_LABEL_BYTES>::new();
                let _ = write!(
                    writer,
                    "{} {}",
                    vocab.display_token(PromptCommandKind::Search),
                    query.as_str()
                );
                writer.finish()
            }
        }
    }

    /// Formats the human-readable label in the English default language pack.
    #[must_use]
    pub fn label_text(self) -> FixedStr<MAX_PROPOSAL_LABEL_BYTES> {
        self.label_for(&EnglishPack::new())
    }
}

/// Single ranked proposal returned by an [`IntentLookup`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RankedProposal {
    action: ResolvedAction,
    confidence: u8,
    score: u32,
}

impl RankedProposal {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(action: ResolvedAction, confidence: u8, score: u32) -> Self {
        Self {
            action,
            confidence,
            score,
        }
    }

    /// Proposed [`ResolvedAction`].
    #[must_use]
    pub const fn action(self) -> ResolvedAction {
        self.action
    }

    /// Normalized confidence (`0..=100`).
    #[must_use]
    pub const fn confidence(self) -> u8 {
        self.confidence
    }

    /// Internal ranking score.
    #[must_use]
    pub const fn score(self) -> u32 {
        self.score
    }

    /// Short category badge for UI display.
    #[must_use]
    pub const fn category(self) -> &'static str {
        self.action.category()
    }

    /// Returns `true` when this proposal is a web search fallback.
    #[must_use]
    pub const fn is_web(self) -> bool {
        self.action.is_web()
    }

    /// Formatted display label localized with `pack`.
    #[must_use]
    pub fn label_for<P: LanguagePack>(self, pack: &P) -> FixedStr<MAX_PROPOSAL_LABEL_BYTES> {
        self.action.label_for(pack)
    }

    /// Formatted display label (e.g., `"Switch to: Build Badger OS"`).
    #[must_use]
    pub fn label_text(self) -> FixedStr<MAX_PROPOSAL_LABEL_BYTES> {
        self.action.label_text()
    }

    /// Optional right-aligned shortcut badge (e.g. `"U"`, `"SHIFT+W"`).
    #[must_use]
    pub fn shortcut_badge(&self) -> Option<&str> {
        self.action.shortcut_badge()
    }
}

/// Fixed-capacity ranked list of [`RankedProposal`]s for live type-ahead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProposalList {
    items: [Option<RankedProposal>; MAX_SUGGESTIONS],
    len: usize,
}

impl ProposalList {
    /// Creates an empty [`ProposalList`].
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            items: [None; MAX_SUGGESTIONS],
            len: 0,
        }
    }

    /// Appends `item` if capacity remains.
    pub fn push(&mut self, item: RankedProposal) {
        if self.len < MAX_SUGGESTIONS {
            self.items[self.len] = Some(item);
            self.len += 1;
        }
    }

    /// Number of ranked proposals.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` when empty.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Returns the proposal at `index`, if present.
    #[must_use]
    pub fn get(&self, index: usize) -> Option<RankedProposal> {
        if index < self.len {
            self.items[index]
        } else {
            None
        }
    }

    /// Top-ranked proposal (triggered by pressing `Enter`).
    #[must_use]
    pub fn top(&self) -> Option<RankedProposal> {
        self.get(0)
    }

    /// Iterates over all ranked proposals in order.
    pub fn iter(&self) -> impl Iterator<Item = RankedProposal> + '_ {
        self.items[..self.len].iter().flatten().copied()
    }
}

/// Polymorphic contract resolving a user's free-text query into ranked [`ProposalList`] actions.
pub trait IntentLookup {
    /// Ranks proposals for `query`.
    fn resolve(&self, query: &str) -> ProposalList;
}

impl<R: IntentLookup + ?Sized> IntentLookup for &R {
    fn resolve(&self, query: &str) -> ProposalList {
        (**self).resolve(query)
    }
}

impl<P: LanguagePack> IntentLookup for Intents<P> {
    fn resolve(&self, query: &str) -> ProposalList {
        let mut out = ProposalList::empty();
        for suggestion in self.rank(query).iter() {
            out.push(RankedProposal::new(
                ResolvedAction::BuiltIn(suggestion.intent()),
                suggestion.confidence(),
                suggestion.score(),
            ));
        }
        out
    }
}

/// [`IntentLookup`] decorator surfacing matching already-open tasks (`Switch to: …`) at the
/// top of suggestions whenever the query matches an active task title.
pub struct OpenTaskLookup<R, const MAX_TASKS: usize = DEFAULT_MAX_OPEN_TASKS> {
    origin: R,
    tasks: [Option<OpenTaskRef>; MAX_TASKS],
    len: usize,
}

impl<R, const MAX_TASKS: usize> OpenTaskLookup<R, MAX_TASKS> {
    /// Code-free primary constructor starting with an empty open-task snapshot.
    #[must_use]
    pub const fn new(origin: R) -> Self {
        Self {
            origin,
            tasks: [None; MAX_TASKS],
            len: 0,
        }
    }

    /// Secondary constructor initializing the decorator immutably from a slice of open tasks.
    #[must_use]
    pub fn from_slice(origin: R, tasks: &[OpenTaskRef]) -> Self {
        let mut resolver = Self::new(origin);
        for &task in tasks {
            if !resolver.add_task(task) {
                break;
            }
        }
        resolver
    }

    /// Registers an open task snapshot into this resolver.
    pub fn add_task(&mut self, task: OpenTaskRef) -> bool {
        if self.len >= MAX_TASKS {
            return false;
        }
        self.tasks[self.len] = Some(task);
        self.len += 1;
        true
    }

    /// Borrows the wrapped [`IntentLookup`].
    #[must_use]
    pub const fn origin(&self) -> &R {
        &self.origin
    }
}

impl<R: IntentLookup, const MAX_TASKS: usize> IntentLookup for OpenTaskLookup<R, MAX_TASKS> {
    fn resolve(&self, query: &str) -> ProposalList {
        let trimmed = query.trim();
        let base = self.origin.resolve(query);
        if trimmed.is_empty() || self.len == 0 {
            return base;
        }

        let tokenizer = UmlautFoldedTokens::new(AsciiTokens::new());
        let query_tokens = tokenizer.tokens(trimmed);
        let mut matched = [None; MAX_TASKS];
        let mut matched_len = 0usize;

        for task in self.tasks[..self.len].iter().flatten().copied() {
            let score = score_open_task(task, &query_tokens, &tokenizer);
            if score >= OPEN_TASK_MIN_SCORE {
                let conf = score_to_confidence(score).max(75);
                matched[matched_len] = Some(RankedProposal::new(
                    ResolvedAction::SwitchTask {
                        task_id: task.task_id(),
                        title: task.title_fixed(),
                    },
                    conf,
                    score,
                ));
                matched_len += 1;
            }
        }

        if matched_len == 0 {
            return base;
        }

        sort_proposals_desc(&mut matched[..matched_len]);

        let mut out = ProposalList::empty();
        // Surface matching open tasks at the very top (up to MAX_SUGGESTIONS - 1 so at least one
        // base action remains reachable unless base is empty).
        let max_switches = if base.is_empty() {
            MAX_SUGGESTIONS
        } else {
            MAX_SUGGESTIONS.saturating_sub(1)
        };
        for item in matched[..matched_len].iter().flatten().take(max_switches) {
            out.push(*item);
        }
        for item in base.iter() {
            out.push(item);
        }
        out
    }
}

/// [`IntentLookup`] decorator merging declarative [`ManifestIntentEntry`] app intents and
/// seed phrases into live suggestions.
pub struct ManifestLookup<R, const MAX_ENTRIES: usize = DEFAULT_MAX_MANIFEST_ENTRIES> {
    origin: R,
    entries: [Option<ManifestIntentEntry>; MAX_ENTRIES],
    len: usize,
}

impl<R, const MAX_ENTRIES: usize> ManifestLookup<R, MAX_ENTRIES> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: R) -> Self {
        Self {
            origin,
            entries: [None; MAX_ENTRIES],
            len: 0,
        }
    }

    /// Secondary constructor initializing the decorator immutably from a slice of manifest entries.
    #[must_use]
    pub fn from_slice(origin: R, entries: &[ManifestIntentEntry]) -> Self {
        let mut resolver = Self::new(origin);
        for &entry in entries {
            if !resolver.register(entry) {
                break;
            }
        }
        resolver
    }

    /// Registers a declarative [`ManifestIntentEntry`].
    pub fn register(&mut self, entry: ManifestIntentEntry) -> bool {
        if self.len >= MAX_ENTRIES {
            return false;
        }
        self.entries[self.len] = Some(entry);
        self.len += 1;
        true
    }

    /// Borrows the wrapped [`IntentLookup`].
    #[must_use]
    pub const fn origin(&self) -> &R {
        &self.origin
    }
}

impl<R: IntentLookup, const MAX_ENTRIES: usize> IntentLookup for ManifestLookup<R, MAX_ENTRIES> {
    fn resolve(&self, query: &str) -> ProposalList {
        let trimmed = query.trim();
        let base = self.origin.resolve(query);
        if trimmed.is_empty() || self.len == 0 {
            return base;
        }

        let tokenizer = UmlautFoldedTokens::new(AsciiTokens::new());
        let query_tokens = tokenizer.tokens(trimmed);
        let mut manifest_hits = [None; MAX_ENTRIES];
        let mut hit_len = 0usize;

        for entry in self.entries[..self.len].iter().flatten().copied() {
            let score = score_manifest_entry(&entry, &query_tokens, &tokenizer);
            let conf = score_to_confidence(score);
            if conf >= CONFIDENCE_THRESHOLD {
                manifest_hits[hit_len] = Some(RankedProposal::new(
                    ResolvedAction::LaunchApp {
                        app_id: entry.app_id(),
                        intent: entry.intent(),
                        label: entry.label,
                    },
                    conf,
                    score,
                ));
                hit_len += 1;
            }
        }

        if hit_len == 0 {
            return base;
        }

        merge_ranked_proposals(&mut manifest_hits[..hit_len], base)
    }
}

/// Maximum number of recently saved catalog items surfaced at the top of an empty Intent Search.
const MAX_RECENT_EMPTY_SUGGESTIONS: usize = 2;

/// [`IntentLookup`] decorator surfacing content-addressed objects (notes, sheets, photos,
/// Git projects) indexed by title and tags in [`ContentCatalog`] — zero folder paths (ADR-002).
///
/// On an empty query, surfaces up to two recently saved **unopened** items ahead of the starter
/// actions so beginners can reopen closed files without remembering titles or search keywords,
/// while never suggesting files already open in the workspace.
#[derive(Debug)]
pub struct ContentSearchLookup<'a, R, const MAX_RECORDS: usize = DEFAULT_MAX_CATALOG_RECORDS> {
    origin: R,
    catalog: &'a ContentCatalog<MAX_RECORDS>,
    open_hashes: &'a [ContentHash],
}

impl<'a, R, const MAX_RECORDS: usize> ContentSearchLookup<'a, R, MAX_RECORDS> {
    /// Code-free primary constructor excluding `open_hashes` from empty-query recent suggestions.
    #[must_use]
    pub const fn with_open_hashes(
        origin: R,
        catalog: &'a ContentCatalog<MAX_RECORDS>,
        open_hashes: &'a [ContentHash],
    ) -> Self {
        Self {
            origin,
            catalog,
            open_hashes,
        }
    }

    /// Secondary constructor without open-file filtering.
    #[must_use]
    pub const fn new(origin: R, catalog: &'a ContentCatalog<MAX_RECORDS>) -> Self {
        Self::with_open_hashes(origin, catalog, &[])
    }

    /// Borrows the wrapped [`IntentLookup`].
    #[must_use]
    pub const fn origin(&self) -> &R {
        &self.origin
    }

    /// Borrows the underlying [`ContentCatalog`].
    #[must_use]
    pub const fn catalog(&self) -> &ContentCatalog<MAX_RECORDS> {
        self.catalog
    }

    fn recent_proposals(&self, base: ProposalList) -> ProposalList {
        let mut out = ProposalList::empty();
        let mut unopened_count = 0usize;
        for record in self
            .catalog
            .records()
            .rev()
            .filter(|rec| !self.open_hashes.contains(&rec.hash()))
        {
            if unopened_count < MAX_RECENT_EMPTY_SUGGESTIONS {
                out.push(RankedProposal::new(
                    ResolvedAction::OpenContent {
                        hash: record.hash(),
                        kind: record.kind(),
                        title: FixedStr::from_str_truncating(record.title().as_str()),
                    },
                    55,
                    25u32.saturating_sub(unopened_count as u32),
                ));
            }
            unopened_count += 1;
        }
        if unopened_count == 0 {
            return base;
        }

        let library_entry = (unopened_count > MAX_RECENT_EMPTY_SUGGESTIONS && !base.is_empty())
            .then(|| {
                base.iter()
                    .find(|p| p.action() == ResolvedAction::BuiltIn(IntentKind::ContentLibrary))
                    .unwrap_or_else(|| {
                        RankedProposal::new(
                            ResolvedAction::BuiltIn(IntentKind::ContentLibrary),
                            50,
                            19,
                        )
                    })
            });
        let mut library_included = false;

        for item in base.iter() {
            if out.len() >= MAX_SUGGESTIONS {
                break;
            }
            let is_library = item.action() == ResolvedAction::BuiltIn(IntentKind::ContentLibrary);
            if out.len() + 1 == MAX_SUGGESTIONS && !library_included && !is_library {
                if let Some(lib) = library_entry {
                    out.push(lib);
                    break;
                }
            }
            if is_library {
                library_included = true;
            }
            out.push(item);
        }

        out
    }
}

impl<R: IntentLookup, const MAX_RECORDS: usize> IntentLookup
    for ContentSearchLookup<'_, R, MAX_RECORDS>
{
    fn resolve(&self, query: &str) -> ProposalList {
        let trimmed = query.trim();
        let base = self.origin.resolve(query);
        if self.catalog.is_empty() {
            return base;
        }
        if trimmed.is_empty() {
            return self.recent_proposals(base);
        }

        // Extract optional strict `#tag` filters (work across all ContentKinds!).
        let mut required_tags = [None; 4];
        let mut required_len = 0usize;
        let mut has_non_tag_word = false;
        for word in trimmed.split_whitespace() {
            if let Some(raw_tag) = word.strip_prefix('#') {
                if let Ok(tag) = ContentTag::parse_normalized(raw_tag) {
                    if required_len < required_tags.len() {
                        required_tags[required_len] = Some(tag);
                        required_len += 1;
                    }
                    continue;
                }
            }
            has_non_tag_word = true;
        }

        let tokenizer = UmlautFoldedTokens::new(AsciiTokens::new());
        let query_tokens = tokenizer.tokens(trimmed);
        let mut hits = [None; MAX_RECORDS];
        let mut hit_len = 0usize;

        for record in self.catalog.records() {
            if required_len > 0
                && !required_tags[..required_len]
                    .iter()
                    .flatten()
                    .all(|&req| record.has_tag(req))
            {
                continue;
            }
            let score = if required_len > 0 && !has_non_tag_word {
                120
            } else {
                score_content_record(record, &query_tokens, &tokenizer)
            };
            let conf = score_to_confidence(score);
            if conf >= CONFIDENCE_THRESHOLD && hit_len < hits.len() {
                hits[hit_len] = Some(RankedProposal::new(
                    ResolvedAction::OpenContent {
                        hash: record.hash(),
                        kind: record.kind(),
                        title: FixedStr::from_str_truncating(record.title().as_str()),
                    },
                    conf,
                    score,
                ));
                hit_len += 1;
            }
        }

        if hit_len == 0 {
            return base;
        }
        merge_ranked_proposals(&mut hits[..hit_len], base)
    }
}

/// Algebraic tag-command mode inside [`TagContentLookup`] (zero boolean flags).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TagCommandMode {
    /// Fresh `tag <name>` command: attaches absent tags and detaches existing ones.
    Toggle,
    /// Opened by selecting an existing tag chip `from`: editing to another name proposes an
    /// atomic in-place [`TagEdit::Replace`], while confirming `from` detaches it.
    Replace(ContentTag),
}

/// Internal [`IntentLookup`] decorator suggesting existing catalog tags not yet attached to the
/// focused object (or draft) when the user types `"tag "` or `"tag <prefix>"`.
#[derive(Debug)]
struct TagSuggestionsLookup<'a, R, const MAX_RECORDS: usize = DEFAULT_MAX_CATALOG_RECORDS> {
    origin: R,
    target: Option<ContentTarget>,
    mode: TagCommandMode,
    catalog: &'a ContentCatalog<MAX_RECORDS>,
}

impl<'a, R, const MAX_RECORDS: usize> TagSuggestionsLookup<'a, R, MAX_RECORDS> {
    const fn new(
        origin: R,
        target: Option<ContentTarget>,
        mode: TagCommandMode,
        catalog: &'a ContentCatalog<MAX_RECORDS>,
    ) -> Self {
        Self {
            origin,
            target,
            mode,
            catalog,
        }
    }
}

impl<R: IntentLookup, const MAX_RECORDS: usize> IntentLookup
    for TagSuggestionsLookup<'_, R, MAX_RECORDS>
{
    fn resolve(&self, query: &str) -> ProposalList {
        let base = self.origin.resolve(query);
        let Some(target) = self.target else {
            return base;
        };
        let Some(record) = target.resolve_record(self.catalog) else {
            return base;
        };
        let Some(invocation) = TagCommand::new().recognize(query) else {
            return base;
        };
        let arg = invocation.argument().trim();
        let prefix = if arg.is_empty() {
            None
        } else {
            match ContentTag::parse_normalized(arg) {
                Ok(parsed) => Some(parsed),
                Err(_) => return base,
            }
        };
        let (all_tags, tag_len) = self.catalog.distinct_tags::<16>(None);
        let mut hits = [None; MAX_SUGGESTIONS];
        let mut hit_len = 0usize;
        for tag in all_tags[..tag_len].iter().flatten().copied() {
            if record.is_some_and(|rec| rec.has_tag(tag)) {
                continue;
            }
            if let Some(pref) = prefix {
                if tag == pref || !tag.as_str().starts_with(pref.as_str()) {
                    continue;
                }
            }
            if hit_len >= MAX_SUGGESTIONS.saturating_sub(1) {
                break;
            }
            let edit = match self.mode {
                TagCommandMode::Toggle => TagEdit::Attach(tag),
                TagCommandMode::Replace(from) => TagEdit::Replace { from, to: tag },
            };
            hits[hit_len] = Some(RankedProposal::new(
                ResolvedAction::TagContent { target, edit },
                90,
                132u32.saturating_sub(hit_len as u32),
            ));
            hit_len += 1;
        }
        if hit_len == 0 {
            return base;
        }
        merge_ranked_proposals(&mut hits[..hit_len], base)
    }
}

/// Internal [`IntentLookup`] decorator resolving an explicit `"tag <name>"` command under
/// [`TagCommandMode`] (`Toggle` vs. atomic `Replace`).
#[derive(Debug)]
struct TagCommandLookup<'a, R, const MAX_RECORDS: usize = DEFAULT_MAX_CATALOG_RECORDS> {
    origin: R,
    target: Option<ContentTarget>,
    mode: TagCommandMode,
    catalog: &'a ContentCatalog<MAX_RECORDS>,
}

impl<'a, R, const MAX_RECORDS: usize> TagCommandLookup<'a, R, MAX_RECORDS> {
    const fn new(
        origin: R,
        target: Option<ContentTarget>,
        mode: TagCommandMode,
        catalog: &'a ContentCatalog<MAX_RECORDS>,
    ) -> Self {
        Self {
            origin,
            target,
            mode,
            catalog,
        }
    }
}

impl<R: IntentLookup, const MAX_RECORDS: usize> IntentLookup
    for TagCommandLookup<'_, R, MAX_RECORDS>
{
    fn resolve(&self, query: &str) -> ProposalList {
        let base = self.origin.resolve(query);
        let Some(target) = self.target else {
            return base;
        };
        let Some(record) = target.resolve_record(self.catalog) else {
            return base;
        };
        let Some(invocation) = TagCommand::new().recognize(query) else {
            return base;
        };
        let arg = invocation.argument().trim();
        let Ok(tag) = ContentTag::parse_normalized(arg) else {
            return base;
        };
        let (edit, score) = match self.mode {
            TagCommandMode::Replace(from) if tag != from => {
                (TagEdit::Replace { from, to: tag }, 150)
            }
            TagCommandMode::Replace(from) if record.is_some_and(|rec| rec.has_tag(from)) => {
                (TagEdit::Detach(from), 145)
            }
            _ if record.is_some_and(|rec| rec.has_tag(tag)) => (TagEdit::Detach(tag), 145),
            _ => (TagEdit::Attach(tag), 145),
        };
        let mut hit = [Some(RankedProposal::new(
            ResolvedAction::TagContent { target, edit },
            98,
            score,
        ))];
        merge_ranked_proposals(&mut hit, base)
    }
}

/// Named [`IntentLookup`] envelope (per R15) composing [`TagSuggestionsLookup`] (catalog tag
/// autocomplete on `"tag "` / `"tag <prefix>"`) and [`TagCommandLookup`] (`"tag <name>"` toggle
/// or atomic in-place replacement) for any saved content object or unsaved focused draft across
/// every file type.
#[derive(Debug)]
pub struct TagContentLookup<'a, R, const MAX_RECORDS: usize = DEFAULT_MAX_CATALOG_RECORDS> {
    inner: TagCommandLookup<'a, TagSuggestionsLookup<'a, R, MAX_RECORDS>, MAX_RECORDS>,
}

impl<'a, R, const MAX_RECORDS: usize> TagContentLookup<'a, R, MAX_RECORDS> {
    /// Code-free primary constructor for standard toggle + catalog autocomplete mode.
    #[must_use]
    pub const fn new(
        origin: R,
        target: Option<ContentTarget>,
        catalog: &'a ContentCatalog<MAX_RECORDS>,
    ) -> Self {
        Self::with_mode(origin, target, TagCommandMode::Toggle, catalog)
    }

    /// Secondary constructor scoped to editing an existing tag chip `from` (proposing atomic
    /// [`TagEdit::Replace`] when the user types another tag name, or [`TagEdit::Detach`] on `from`).
    #[must_use]
    pub const fn replacing(
        origin: R,
        target: Option<ContentTarget>,
        from: ContentTag,
        catalog: &'a ContentCatalog<MAX_RECORDS>,
    ) -> Self {
        Self::with_mode(origin, target, TagCommandMode::Replace(from), catalog)
    }

    const fn with_mode(
        origin: R,
        target: Option<ContentTarget>,
        mode: TagCommandMode,
        catalog: &'a ContentCatalog<MAX_RECORDS>,
    ) -> Self {
        Self {
            inner: TagCommandLookup::new(
                TagSuggestionsLookup::new(origin, target, mode, catalog),
                target,
                mode,
                catalog,
            ),
        }
    }
}

impl<R: IntentLookup, const MAX_RECORDS: usize> IntentLookup
    for TagContentLookup<'_, R, MAX_RECORDS>
{
    fn resolve(&self, query: &str) -> ProposalList {
        self.inner.resolve(query)
    }
}

/// [`IntentLookup`] decorator parsing the OS-wide filetype-agnostic rename command
/// (`title <name>` / `rename <name>` + active-language aliases such as German `titel`/`umbenennen`)
/// targeting the currently focused saved content object or unsaved document draft.
#[derive(Debug)]
pub struct RenameContentLookup<'a, R, const MAX_RECORDS: usize = DEFAULT_MAX_CATALOG_RECORDS> {
    origin: R,
    target: Option<ContentTarget>,
    catalog: &'a ContentCatalog<MAX_RECORDS>,
    vocab: CommandVocabulary,
}

impl<'a, R, const MAX_RECORDS: usize> RenameContentLookup<'a, R, MAX_RECORDS> {
    /// Code-free primary constructor using `vocab`.
    #[must_use]
    pub const fn with_vocabulary(
        origin: R,
        target: Option<ContentTarget>,
        catalog: &'a ContentCatalog<MAX_RECORDS>,
        vocab: CommandVocabulary,
    ) -> Self {
        Self {
            origin,
            target,
            catalog,
            vocab,
        }
    }

    /// Secondary constructor using English default rename commands only.
    #[must_use]
    pub const fn new(
        origin: R,
        target: Option<ContentTarget>,
        catalog: &'a ContentCatalog<MAX_RECORDS>,
    ) -> Self {
        Self::with_vocabulary(origin, target, catalog, CommandVocabulary::english())
    }

    /// Secondary constructor bound to `pack`'s active command vocabulary.
    #[must_use]
    pub fn for_language<P: LanguagePack>(
        origin: R,
        target: Option<ContentTarget>,
        catalog: &'a ContentCatalog<MAX_RECORDS>,
        pack: &P,
    ) -> Self {
        Self::with_vocabulary(origin, target, catalog, pack.command_vocabulary())
    }
}

impl<R: IntentLookup, const MAX_RECORDS: usize> IntentLookup
    for RenameContentLookup<'_, R, MAX_RECORDS>
{
    fn resolve(&self, query: &str) -> ProposalList {
        let base = self.origin.resolve(query);
        let Some(target) = self.target else {
            return base;
        };
        if target.resolve_record(self.catalog).is_none() {
            return base;
        }
        let Some(invocation) = RenameCommand::with_vocabulary(self.vocab).recognize(query) else {
            return base;
        };
        let Ok(title) = ContentTitle::parse(invocation.argument().trim()) else {
            return base;
        };
        let mut hit = [Some(RankedProposal::new(
            ResolvedAction::RenameContent { target, title },
            98,
            148,
        ))];
        merge_ranked_proposals(&mut hit, base)
    }
}

/// Zero-heap ASCII case-insensitive + German umlaut-folded substring matcher for full-text file
/// search (`search //headline`, `search steuerberater`, `suche buero` ↔ `"Büro"`).
#[must_use]
pub fn text_matches_needle(haystack: &str, needle: &str) -> bool {
    let needle_trimmed = needle.trim();
    if needle_trimmed.is_empty() {
        return false;
    }
    if contains_ascii_ci(haystack.as_bytes(), needle_trimmed.as_bytes()) {
        return true;
    }
    contains_folded(haystack, needle_trimmed)
}

fn contains_ascii_ci(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || needle.len() > haystack.len() {
        return false;
    }
    haystack
        .windows(needle.len())
        .any(|window| window.eq_ignore_ascii_case(needle))
}

fn fold_into<const N: usize>(input: &str, out: &mut [u8; N]) -> usize {
    let mut len = 0usize;
    for ch in input.chars() {
        let slice: &[u8] = match ch {
            'ä' | 'Ä' => b"ae",
            'ö' | 'Ö' => b"oe",
            'ü' | 'Ü' => b"ue",
            'ß' => b"ss",
            c if c.is_ascii() => {
                if len < N {
                    out[len] = (c as u8).to_ascii_lowercase();
                    len += 1;
                }
                continue;
            }
            _ => continue,
        };
        if len + slice.len() > N {
            break;
        }
        out[len..len + slice.len()].copy_from_slice(slice);
        len += slice.len();
    }
    len
}

fn contains_folded(haystack: &str, needle: &str) -> bool {
    let mut nbuf = [0u8; 64];
    let nlen = fold_into(needle, &mut nbuf);
    if nlen == 0 {
        return false;
    }
    let mut hbuf = [0u8; 1024];
    let hlen = fold_into(haystack, &mut hbuf);
    if nlen > hlen {
        return false;
    }
    hbuf[..hlen].windows(nlen).any(|w| w == &nbuf[..nlen])
}

/// Minimal 1-method, `dyn`-compatible (`R14`/`R15`) contract checking whether a cataloged object's
/// persisted body matches a full-text search needle.
pub trait ContentBodySearch {
    /// Returns `true` when the persisted body at `hash` matches `needle`.
    fn body_matches(&self, hash: ContentHash, needle: &str) -> bool;
}

impl<B: ContentBodySearch + ?Sized> ContentBodySearch for &B {
    fn body_matches(&self, hash: ContentHash, needle: &str) -> bool {
        (**self).body_matches(hash, needle)
    }
}

/// Null-object [`ContentBodySearch`] matching no bodies (used when only catalog metadata is wired).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NoBodySearch;

impl ContentBodySearch for NoBodySearch {
    fn body_matches(&self, _hash: ContentHash, _needle: &str) -> bool {
        false
    }
}

/// Deterministic zero-heap fake [`ContentBodySearch`] for host unit tests (`R16`).
#[derive(Clone, Copy, Debug)]
pub struct FakeBodySearch<const N: usize> {
    entries: [Option<(ContentHash, &'static str)>; N],
    len: usize,
}

impl<const N: usize> FakeBodySearch<N> {
    /// Code-free primary constructor starting empty.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: [None; N],
            len: 0,
        }
    }

    /// Registers a persisted `(hash, body)` pair for deterministic matching.
    pub fn insert(&mut self, hash: ContentHash, body: &'static str) -> bool {
        if self.len >= N {
            return false;
        }
        self.entries[self.len] = Some((hash, body));
        self.len += 1;
        true
    }
}

impl<const N: usize> Default for FakeBodySearch<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> ContentBodySearch for FakeBodySearch<N> {
    fn body_matches(&self, hash: ContentHash, needle: &str) -> bool {
        self.entries[..self.len]
            .iter()
            .flatten()
            .find(|(h, _)| *h == hash)
            .is_some_and(|(_, body)| text_matches_needle(body, needle))
    }
}

/// Named [`IntentLookup`] envelope (`R15`) handling explicit first-word global commands
/// (`web <query>`, `search <query>` / DE `suche <query>`, `calc <expr>` / DE `rechner <expr>`)
/// and upgrading plain-query proposals with self-teaching command labels (`web <query>`,
/// `search <query>` / `suche <query>`).
pub struct IntentCommandLookup<'a, R, const MAX_RECORDS: usize = DEFAULT_MAX_CATALOG_RECORDS> {
    origin: R,
    catalog: &'a ContentCatalog<MAX_RECORDS>,
    body: &'a dyn ContentBodySearch,
    vocab: CommandVocabulary,
}

impl<'a, R, const MAX_RECORDS: usize> IntentCommandLookup<'a, R, MAX_RECORDS> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn with_vocabulary(
        origin: R,
        catalog: &'a ContentCatalog<MAX_RECORDS>,
        body: &'a dyn ContentBodySearch,
        vocab: CommandVocabulary,
    ) -> Self {
        Self {
            origin,
            catalog,
            body,
            vocab,
        }
    }

    /// Secondary constructor bound to `pack`'s active command vocabulary.
    #[must_use]
    pub fn for_language<P: LanguagePack>(
        origin: R,
        catalog: &'a ContentCatalog<MAX_RECORDS>,
        body: &'a dyn ContentBodySearch,
        pack: &P,
    ) -> Self {
        Self::with_vocabulary(origin, catalog, body, pack.command_vocabulary())
    }

    fn resolve_file_search(&self, needle: &str) -> ProposalList {
        let mut out = ProposalList::empty();
        if needle.is_empty() {
            for (idx, record) in self
                .catalog
                .records()
                .rev()
                .take(MAX_RECENT_EMPTY_SUGGESTIONS)
                .enumerate()
            {
                out.push(RankedProposal::new(
                    ResolvedAction::OpenContent {
                        hash: record.hash(),
                        kind: record.kind(),
                        title: FixedStr::from_str_truncating(record.title().as_str()),
                    },
                    60,
                    30u32.saturating_sub(idx as u32),
                ));
            }
            out.push(RankedProposal::new(
                ResolvedAction::BuiltIn(IntentKind::ContentLibrary),
                55,
                20,
            ));
            return out;
        }

        let mut hits = [None; MAX_RECORDS];
        let mut hit_len = 0usize;
        for record in self.catalog.records() {
            let score = if text_matches_needle(record.title().as_str(), needle) {
                140
            } else if record
                .tags()
                .any(|tag| text_matches_needle(tag.as_str(), needle))
            {
                130
            } else if self.body.body_matches(record.hash(), needle) {
                115
            } else {
                0
            };
            if score > 0 && hit_len < hits.len() {
                hits[hit_len] = Some(RankedProposal::new(
                    ResolvedAction::OpenContent {
                        hash: record.hash(),
                        kind: record.kind(),
                        title: FixedStr::from_str_truncating(record.title().as_str()),
                    },
                    score_to_confidence(score),
                    score,
                ));
                hit_len += 1;
            }
        }
        if hit_len == 0 {
            out.push(RankedProposal::new(
                ResolvedAction::BuiltIn(IntentKind::ContentLibrary),
                50,
                20,
            ));
            return out;
        }
        sort_proposals_desc(&mut hits[..hit_len]);
        for item in hits[..hit_len].iter().flatten().take(MAX_SUGGESTIONS) {
            out.push(*item);
        }
        out
    }

    fn decorate_plain(&self, trimmed: &str, base: ProposalList) -> ProposalList {
        let mut out = ProposalList::empty();
        let has_content = base
            .iter()
            .any(|p| matches!(p.action(), ResolvedAction::OpenContent { .. }));
        let top_is_command_or_answer = base.top().is_some_and(|p| {
            matches!(
                p.action(),
                ResolvedAction::TagContent { .. }
                    | ResolvedAction::RenameContent { .. }
                    | ResolvedAction::AppCommand { .. }
                    | ResolvedAction::QuickSystem(_)
                    | ResolvedAction::InlineAnswer(_)
            )
        });
        let suggest_file_search =
            !has_content && !self.catalog.is_empty() && !top_is_command_or_answer;
        let mut search_inserted = false;

        for (idx, item) in base.iter().enumerate() {
            if out.len() >= MAX_SUGGESTIONS {
                break;
            }
            let upgraded = match item.action() {
                ResolvedAction::BuiltIn(IntentKind::WebSearch) => RankedProposal::new(
                    ResolvedAction::WebQuery(FixedStr::from_str_truncating(trimmed)),
                    item.confidence(),
                    item.score(),
                ),
                _ => item,
            };
            out.push(upgraded);
            if idx == 0 && suggest_file_search && out.len() < MAX_SUGGESTIONS {
                out.push(RankedProposal::new(
                    ResolvedAction::SearchFiles(FixedStr::from_str_truncating(trimmed)),
                    60,
                    item.score().saturating_sub(1),
                ));
                search_inserted = true;
            }
        }
        if suggest_file_search && !search_inserted && out.len() < MAX_SUGGESTIONS {
            out.push(RankedProposal::new(
                ResolvedAction::SearchFiles(FixedStr::from_str_truncating(trimmed)),
                60,
                40,
            ));
        }
        out
    }
}

impl<R: IntentLookup, const MAX_RECORDS: usize> IntentLookup
    for IntentCommandLookup<'_, R, MAX_RECORDS>
{
    fn resolve(&self, query: &str) -> ProposalList {
        if let Some(invocation) = WebCommand::with_vocabulary(self.vocab).recognize(query) {
            let mut out = ProposalList::empty();
            out.push(RankedProposal::new(
                ResolvedAction::WebQuery(FixedStr::from_str_truncating(
                    invocation.argument().trim(),
                )),
                99,
                160,
            ));
            return out;
        }
        if let Some(invocation) = SearchCommand::with_vocabulary(self.vocab).recognize(query) {
            return self.resolve_file_search(invocation.argument().trim());
        }
        if let Some(invocation) = CalcCommand::with_vocabulary(self.vocab).recognize(query) {
            let arg = invocation.argument().trim();
            let mut out = ProposalList::empty();
            if !arg.is_empty() {
                for item in self.origin.resolve(arg).iter() {
                    if matches!(
                        item.action(),
                        ResolvedAction::InlineAnswer(ans)
                            if ans.intent() == IntentKind::CalculatorOpen
                    ) {
                        out.push(item);
                        return out;
                    }
                }
            }
            out.push(RankedProposal::new(
                ResolvedAction::BuiltIn(IntentKind::CalculatorOpen),
                90,
                140,
            ));
            return out;
        }

        let trimmed = query.trim();
        let base = self.origin.resolve(query);
        if trimmed.is_empty() {
            return base;
        }
        self.decorate_plain(trimmed, base)
    }
}

/// [`IntentLookup`] decorator ranking executable commands published by the focused app task
/// alongside their shortcut badges using a language-pure [`LanguagePack`], without coupling
/// `badger-intent` to any specific application.
#[derive(Clone, Copy, Debug)]
pub struct AppCommandLookup<'a, R, P = SystemLanguagePack> {
    origin: R,
    task_id: u16,
    commands: &'a [AppCommandSpec],
    pack: P,
}

impl<'a, R> AppCommandLookup<'a, R, SystemLanguagePack> {
    /// Secondary constructor decorating `origin` with the deterministic English default pack.
    #[must_use]
    pub const fn new(origin: R, task_id: u16, commands: &'a [AppCommandSpec]) -> Self {
        Self::for_language(origin, task_id, commands, SystemLanguagePack::english())
    }
}

impl<'a, R, P> AppCommandLookup<'a, R, P> {
    /// Code-free primary constructor decorating `origin` with `pack`.
    #[must_use]
    pub const fn for_language(
        origin: R,
        task_id: u16,
        commands: &'a [AppCommandSpec],
        pack: P,
    ) -> Self {
        Self {
            origin,
            task_id,
            commands,
            pack,
        }
    }
}

impl<R: IntentLookup, P: LanguagePack> IntentLookup for AppCommandLookup<'_, R, P> {
    fn resolve(&self, query: &str) -> ProposalList {
        let trimmed = query.trim();
        let base = self.origin.resolve(query);
        if trimmed.is_empty() || self.commands.is_empty() {
            return base;
        }

        let mut hits = [None; MAX_APP_COMMAND_HITS];
        let mut hit_len = 0usize;
        for &cmd in self.commands {
            if let Some(proposal) = cmd.match_proposal_in(self.task_id, trimmed, &self.pack) {
                if hit_len < hits.len() {
                    hits[hit_len] = Some(proposal);
                    hit_len += 1;
                }
            }
        }
        if hit_len == 0 {
            return base;
        }
        merge_ranked_proposals(&mut hits[..hit_len], base)
    }
}

/// Deterministic fake [`IntentLookup`] returning a fixed [`ProposalList`] for unit tests.
#[derive(Clone, Copy, Debug)]
pub struct FakeIntentLookup {
    proposals: ProposalList,
}

impl FakeIntentLookup {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(proposals: ProposalList) -> Self {
        Self { proposals }
    }
}

impl IntentLookup for FakeIntentLookup {
    fn resolve(&self, _query: &str) -> ProposalList {
        self.proposals
    }
}

fn merge_ranked_proposals(hits: &mut [Option<RankedProposal>], base: ProposalList) -> ProposalList {
    sort_proposals_desc(hits);

    let mut combined = [None; MAX_SUGGESTIONS * 2];
    let mut combined_len = 0usize;
    let mut web_fallback = None;

    for item in hits.iter().flatten() {
        if combined_len < combined.len() {
            combined[combined_len] = Some(*item);
            combined_len += 1;
        }
    }
    for item in base.iter() {
        if item.is_web() {
            web_fallback = Some(item);
        } else if combined_len < combined.len() {
            combined[combined_len] = Some(item);
            combined_len += 1;
        }
    }

    sort_proposals_desc(&mut combined[..combined_len]);

    let mut out = ProposalList::empty();
    let non_web_limit = if web_fallback.is_some() {
        MAX_SUGGESTIONS.saturating_sub(1)
    } else {
        MAX_SUGGESTIONS
    };
    for item in combined[..combined_len]
        .iter()
        .flatten()
        .take(non_web_limit)
    {
        out.push(*item);
    }
    if let Some(web) = web_fallback {
        out.push(web);
    }
    out
}

fn score_content_record<T: QueryTokens>(
    record: &ContentRecord,
    query_tokens: &crate::TokenList,
    tokenizer: &T,
) -> u32 {
    if query_tokens.is_empty() {
        return 0;
    }

    let title_tokens = tokenizer.tokens(record.title().as_str());
    let mut evidence = 0u32;
    let mut matched = 0u32;

    for qtok in query_tokens.iter() {
        let mut best = 0u32;
        for ttok in title_tokens.iter() {
            best = best.max(match_weight(qtok, ttok, 90));
        }
        for tag in record.tags() {
            for tag_tok in tokenizer.tokens(tag.as_str()).iter() {
                best = best.max(match_weight(qtok, tag_tok, 86));
            }
        }
        for term in record.kind().search_terms() {
            best = best.max(match_weight(qtok, term, 72));
        }
        if best > 0 {
            evidence = evidence.saturating_add(best);
            matched += 1;
        }
    }

    if matched == 0 {
        return 0;
    }
    let coverage = (matched * 16) / (query_tokens.len() as u32);
    evidence.saturating_add(coverage)
}

/// [`IntentLookup`] decorator enforcing strict air-gapped / `Offline` policy by filtering
/// out [`IntentKind::WebSearch`] proposals.
#[derive(Debug)]
pub struct OfflineOnlyLookup<R> {
    origin: R,
}

impl<R> OfflineOnlyLookup<R> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(origin: R) -> Self {
        Self { origin }
    }

    /// Borrows the wrapped [`IntentLookup`].
    #[must_use]
    pub const fn origin(&self) -> &R {
        &self.origin
    }
}

impl<R: IntentLookup> IntentLookup for OfflineOnlyLookup<R> {
    fn resolve(&self, query: &str) -> ProposalList {
        let mut out = ProposalList::empty();
        for item in self.origin.resolve(query).iter() {
            if !item.is_web() {
                out.push(item);
            }
        }
        out
    }
}

fn score_open_task<T: QueryTokens>(
    task: OpenTaskRef,
    query_tokens: &crate::TokenList,
    tokenizer: &T,
) -> u32 {
    if query_tokens.is_empty() {
        return 0;
    }
    let title_tokens = tokenizer.tokens(task.title());
    if title_tokens.is_empty() {
        return 0;
    }

    let mut evidence = 0u32;
    let mut matched = 0u32;
    for qtok in query_tokens.iter() {
        let mut best = 0u32;
        for ttok in title_tokens.iter() {
            let hit = match_weight(qtok, ttok, 80);
            if hit > best {
                best = hit;
            }
        }
        if best > 0 {
            evidence = evidence.saturating_add(best);
            matched += 1;
        }
    }
    if matched == 0 {
        return 0;
    }

    let coverage = (matched * 24) / (query_tokens.len() as u32);
    let attention_bonus = if task.needs_attention() { 6 } else { 0 };
    evidence
        .saturating_add(coverage)
        .saturating_add(attention_bonus)
}

fn score_manifest_entry<T: QueryTokens>(
    entry: &ManifestIntentEntry,
    query_tokens: &crate::TokenList,
    tokenizer: &T,
) -> u32 {
    if query_tokens.is_empty() {
        return 0;
    }
    let mut evidence = 0u32;
    let mut matched = 0u32;

    for qtok in query_tokens.iter() {
        let mut best = 0u32;
        for seed in entry.seeds() {
            let seed_tokens = tokenizer.tokens(seed);
            for stok in seed_tokens.iter() {
                let hit = match_weight(qtok, stok, 74);
                if hit > best {
                    best = hit;
                }
            }
        }
        // Also match against the app's own label words.
        let label_tokens = tokenizer.tokens(entry.label());
        for ltok in label_tokens.iter() {
            let hit = match_weight(qtok, ltok, 76);
            if hit > best {
                best = hit;
            }
        }
        if best > 0 {
            evidence = evidence.saturating_add(best);
            matched += 1;
        }
    }

    if matched == 0 {
        return 0;
    }
    let coverage = (matched * 16) / (query_tokens.len() as u32);
    evidence.saturating_add(coverage)
}

fn sort_proposals_desc(items: &mut [Option<RankedProposal>]) {
    let n = items.len();
    for i in 0..n {
        let mut best = i;
        for j in (i + 1)..n {
            let s_j = items[j].map_or(0, RankedProposal::score);
            let s_best = items[best].map_or(0, RankedProposal::score);
            if s_j > s_best {
                best = j;
            }
        }
        items.swap(i, best);
    }
}

struct FixedOutput<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> FixedOutput<N> {
    const fn new() -> Self {
        Self {
            buf: [0; N],
            len: 0,
        }
    }

    fn finish(self) -> FixedStr<N> {
        let s = core::str::from_utf8(&self.buf[..self.len]).unwrap_or("");
        FixedStr::from_str_truncating(s)
    }
}

impl<const N: usize> fmt::Write for FixedOutput<N> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for ch in s.chars() {
            let mut tmp = [0u8; 4];
            let encoded = ch.encode_utf8(&mut tmp).as_bytes();
            if self.len + encoded.len() > N {
                break;
            }
            self.buf[self.len..self.len + encoded.len()].copy_from_slice(encoded);
            self.len += encoded.len();
        }
        Ok(())
    }
}

/// [`IntentLookup`] decorator surfacing trivial one-shot [`QuickAction`]s (ADR-005
/// focus-preservation exception: dark mode, volume, brightness) in a single language-pure
/// [`LanguagePack`].
#[derive(Clone, Copy, Debug)]
pub struct QuickActionLookup<R, P = SystemLanguagePack> {
    origin: R,
    pack: P,
}

impl<R> QuickActionLookup<R, SystemLanguagePack> {
    /// Secondary constructor wrapping `origin` with the deterministic English default pack.
    #[must_use]
    pub const fn new(origin: R) -> Self {
        Self::for_language(origin, SystemLanguagePack::english())
    }
}

impl<R, P> QuickActionLookup<R, P> {
    /// Code-free primary constructor wrapping `origin` with `pack`.
    #[must_use]
    pub const fn for_language(origin: R, pack: P) -> Self {
        Self { origin, pack }
    }

    /// Read-only access to the wrapped resolver.
    #[must_use]
    pub const fn inner(&self) -> &R {
        &self.origin
    }
}

impl<R: IntentLookup, P: LanguagePack> IntentLookup for QuickActionLookup<R, P> {
    fn resolve(&self, query: &str) -> ProposalList {
        let base = self.origin.resolve(query);
        let tokens = self.pack.tokenize(query);
        if tokens.is_empty() {
            return base;
        }

        let mut matches: [Option<RankedProposal>; MAX_SUGGESTIONS] = [None; MAX_SUGGESTIONS];
        let mut match_count = 0usize;

        for action in QuickAction::ALL {
            let score = action.score_in(&tokens, &self.pack);
            if score >= QUICK_ACTION_MIN_SCORE {
                let proposal = RankedProposal::new(
                    ResolvedAction::QuickSystem(action),
                    score_to_confidence(score),
                    score,
                );
                let mut pos = match_count.min(MAX_SUGGESTIONS);
                while pos > 0
                    && matches[pos - 1]
                        .map(|prev| proposal.score() > prev.score())
                        .unwrap_or(true)
                {
                    if pos < MAX_SUGGESTIONS {
                        matches[pos] = matches[pos - 1];
                    }
                    pos -= 1;
                }
                if pos < MAX_SUGGESTIONS {
                    matches[pos] = Some(proposal);
                    if match_count < MAX_SUGGESTIONS {
                        match_count += 1;
                    }
                }
            }
        }

        if match_count == 0 {
            return base;
        }

        let mut merged = ProposalList::empty();
        // Preserve higher-priority OpenTaskSwitch proposals first, then quick actions, then base.
        for item in base.iter() {
            if matches!(item.action(), ResolvedAction::SwitchTask { .. }) {
                merged.push(item);
            }
        }
        for item in matches[..match_count].iter().flatten().copied() {
            merged.push(item);
        }
        for item in base.iter() {
            if !matches!(item.action(), ResolvedAction::SwitchTask { .. }) {
                merged.push(item);
            }
        }
        merged
    }
}

/// Maximum UTF-8 byte length of a query cached by [`StickyIntentLookup`].
pub const MAX_STICKY_QUERY_BYTES: usize = 64;

/// Immutable cached `(query, proposals)` snapshot held inside [`StickyIntentLookup`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct StickyEntry {
    query: FixedStr<MAX_STICKY_QUERY_BYTES>,
    proposals: ProposalList,
}

impl StickyEntry {
    const fn new(query: FixedStr<MAX_STICKY_QUERY_BYTES>, proposals: ProposalList) -> Self {
        Self { query, proposals }
    }

    fn matches(&self, query: &str) -> bool {
        self.query.as_str() == query
    }

    const fn proposals(self) -> ProposalList {
        self.proposals
    }
}

/// Elegant Objects `Sticky` [`IntentLookup`] decorator memoizing the most recent resolved
/// [`ProposalList`] for identical queries so repeated navigation/render frames avoid redundant
/// probabilistic scoring.
#[derive(Debug)]
pub struct StickyIntentLookup<R> {
    origin: R,
    cached: Cell<Option<StickyEntry>>,
}

impl<R> StickyIntentLookup<R> {
    /// Code-free primary constructor wrapping `origin`.
    #[must_use]
    pub const fn new(origin: R) -> Self {
        Self {
            origin,
            cached: Cell::new(None),
        }
    }

    /// Drops the sticky cached result (e.g. after updating learned user weights).
    pub fn invalidate(&self) {
        self.cached.set(None);
    }

    /// Read-only access to the wrapped resolver.
    #[must_use]
    pub const fn inner(&self) -> &R {
        &self.origin
    }

    /// Mutable access to the wrapped resolver, automatically invalidating any cached result.
    pub fn inner_mut(&mut self) -> &mut R {
        self.cached.set(None);
        &mut self.origin
    }
}

impl<R: IntentLookup> IntentLookup for StickyIntentLookup<R> {
    fn resolve(&self, query: &str) -> ProposalList {
        if query.len() > MAX_STICKY_QUERY_BYTES {
            return self.origin.resolve(query);
        }
        if let Some(entry) = self.cached.get() {
            if entry.matches(query) {
                return entry.proposals();
            }
        }
        let proposals = self.origin.resolve(query);
        self.cached.set(Some(StickyEntry::new(
            FixedStr::from_str_truncating(query),
            proposals,
        )));
        proposals
    }
}

/// Composable [`IntentLookup`] decorator enriching proposals with a compact 1-line
/// [`InlineAnswer`] computed by an isolated [`InlineAnswerSource`] app responder.
///
/// When `source` produces an [`InlineAnswer`], it is promoted to rank #0 (replacing any redundant
/// `BuiltIn(answer.intent())` entry from `origin`) while keeping remaining proposals reachable.
#[derive(Clone, Copy, Debug)]
pub struct InlineAnswerLookup<R, S> {
    origin: R,
    source: S,
}

impl<R, S> InlineAnswerLookup<R, S> {
    /// Code-free primary constructor wrapping `origin` with `source`.
    #[must_use]
    pub const fn new(origin: R, source: S) -> Self {
        Self { origin, source }
    }

    /// Read-only access to the wrapped [`IntentLookup`].
    #[must_use]
    pub const fn origin(&self) -> &R {
        &self.origin
    }

    /// Mutable access to the wrapped [`IntentLookup`].
    pub fn origin_mut(&mut self) -> &mut R {
        &mut self.origin
    }
}

impl<R: IntentLookup, S: InlineAnswerSource> IntentLookup for InlineAnswerLookup<R, S> {
    fn resolve(&self, query: &str) -> ProposalList {
        let base = self.origin.resolve(query);
        let Some(answer) = self.source.answer(query) else {
            return base;
        };

        let mut out = ProposalList::empty();
        out.push(RankedProposal::new(
            ResolvedAction::InlineAnswer(answer),
            99,
            120,
        ));
        for item in base.iter() {
            if matches!(item.action(), ResolvedAction::BuiltIn(kind) if kind == answer.intent()) {
                continue;
            }
            out.push(item);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_task_switch_decorator_surfaces_matching_tasks_at_rank_one() {
        let engine = Intents::new();
        let mut resolver = OpenTaskLookup::<_, 8>::new(&engine);
        resolver.add_task(OpenTaskRef::new(1, "Build Badger OS", false));
        resolver.add_task(OpenTaskRef::new(2, "Backup Photos", false));
        resolver.add_task(OpenTaskRef::new(3, "Sync Server", true));

        let res = resolver.resolve("backup");
        let top = res.top().expect("top proposal");
        assert!(matches!(
            top.action(),
            ResolvedAction::SwitchTask { task_id: 2, .. }
        ));
        assert_eq!(top.label_text().as_str(), "Switch to: Backup Photos");
        assert_eq!(top.category(), "Open Task");

        // Typo-tolerant match ("servr" -> "Sync Server")
        let typo = resolver.resolve("servr");
        assert!(matches!(
            typo.top().unwrap().action(),
            ResolvedAction::SwitchTask { task_id: 3, .. }
        ));

        // Unrelated query falls through to base engine
        let unrelated = resolver.resolve("Rezept Pfannkuchen");
        assert_eq!(
            unrelated.top().unwrap().action(),
            ResolvedAction::BuiltIn(IntentKind::WebSearch)
        );
    }

    #[test]
    fn stacked_manifest_open_task_and_offline_decorators_compose_cleanly() {
        let engine = Intents::new();
        let mut manifest_res = ManifestLookup::<_, 4>::new(&engine);
        manifest_res.register(ManifestIntentEntry::new(
            77,
            IntentKind::SpreadsheetCreate,
            "CalcSheet Pro",
            &["buchhaltung", "umsatz", "bilanz"],
        ));

        let mut with_tasks = OpenTaskLookup::<_, 4>::new(manifest_res);
        with_tasks.add_task(OpenTaskRef::new(5, "Export Report", true));

        let offline = OfflineOnlyLookup::new(with_tasks);

        // 1. Declarative manifest seed resolves to LaunchApp(77)
        let app_hit = offline.resolve("buchhaltung");
        assert!(matches!(
            app_hit.top().unwrap().action(),
            ResolvedAction::LaunchApp { app_id: 77, .. }
        ));
        assert_eq!(
            app_hit.top().unwrap().label_text().as_str(),
            "Launch: CalcSheet Pro"
        );

        // 2. Open task title surfaces above manifest & built-ins
        let task_hit = offline.resolve("export");
        assert!(matches!(
            task_hit.top().unwrap().action(),
            ResolvedAction::SwitchTask { task_id: 5, .. }
        ));

        // 3. OfflineOnlyLookup strips WebSearch completely
        let web_query = offline.resolve("Rezept Pfannkuchen");
        assert!(web_query.iter().all(|p| !p.is_web()));
    }

    #[test]
    fn content_search_resolver_discovers_objects_by_tag_or_title_without_folders() {
        use badger_storage::{ContentHash, ContentKind, ContentRecord, ContentTag, ContentTitle};

        let engine = Intents::new();
        let mut catalog = ContentCatalog::<8>::empty();
        let sheet_hash = ContentHash::of(b"steuer-2026");
        let repo_hash = ContentHash::of(b"badger-os-tree");

        catalog = catalog
            .with_record(
                ContentRecord::new(
                    sheet_hash,
                    ContentKind::Spreadsheet,
                    ContentTitle::parse("Steuer 2026").unwrap(),
                )
                .with_tag(ContentTag::parse("finanzen").unwrap())
                .unwrap(),
            )
            .unwrap();
        catalog = catalog
            .with_record(
                ContentRecord::new(
                    repo_hash,
                    ContentKind::Project,
                    ContentTitle::parse("Badger Kernel").unwrap(),
                )
                .with_tag(ContentTag::parse("github").unwrap())
                .unwrap()
                .with_tag(ContentTag::parse("rust").unwrap())
                .unwrap(),
            )
            .unwrap();

        let resolver = ContentSearchLookup::new(&engine, &catalog);

        // Tag-based discovery ("finanzen") without knowing any folder path
        let by_tag = resolver.resolve("finanzen");
        let top_tag = by_tag.top().unwrap();
        assert!(matches!(
            top_tag.action(),
            ResolvedAction::OpenContent { hash, kind: ContentKind::Spreadsheet, .. } if hash == sheet_hash
        ));
        assert_eq!(top_tag.label_text().as_str(), "Open: Steuer 2026");
        assert_eq!(top_tag.category(), "Spreadsheet");

        // Typo-tolerant title/tag discovery ("githb") finds the Git-compatible project
        let by_typo = resolver.resolve("githb");
        assert!(matches!(
            by_typo.top().unwrap().action(),
            ResolvedAction::OpenContent { hash, kind: ContentKind::Project, .. } if hash == repo_hash
        ));
    }

    #[test]
    fn sticky_intent_lookup_memoizes_identical_queries_and_recomputes_on_change() {
        struct CountingLookup<R> {
            origin: R,
            calls: Cell<usize>,
        }

        impl<R> CountingLookup<R> {
            const fn new(origin: R) -> Self {
                Self {
                    origin,
                    calls: Cell::new(0),
                }
            }

            fn calls(&self) -> usize {
                self.calls.get()
            }
        }

        impl<R: IntentLookup> IntentLookup for CountingLookup<R> {
            fn resolve(&self, query: &str) -> ProposalList {
                self.calls.set(self.calls.get().saturating_add(1));
                self.origin.resolve(query)
            }
        }

        let sticky = StickyIntentLookup::new(CountingLookup::new(Intents::new()));
        let first = sticky.resolve("calculator");
        let second = sticky.resolve("calculator");
        assert_eq!(first, second);
        assert_eq!(sticky.inner().calls(), 1);

        let changed = sticky.resolve("spreadsheet");
        assert_ne!(first, changed);
        assert_eq!(sticky.inner().calls(), 2);

        sticky.invalidate();
        let after_invalidation = sticky.resolve("spreadsheet");
        assert_eq!(changed, after_invalidation);
        assert_eq!(sticky.inner().calls(), 3);
    }

    #[test]
    fn inline_answer_lookup_and_chained_source_promote_inline_answer_and_deduplicate() {
        struct FakeInlineSource {
            trigger: &'static str,
            answer: InlineAnswer,
        }

        impl InlineAnswerSource for FakeInlineSource {
            fn answer(&self, query: &str) -> Option<InlineAnswer> {
                if query == self.trigger {
                    Some(self.answer)
                } else {
                    None
                }
            }
        }

        let math = FakeInlineSource {
            trigger: "42 * 13",
            answer: InlineAnswer::new(IntentKind::CalculatorOpen, "= 546", "42 * 13"),
        };
        let clock = FakeInlineSource {
            trigger: "time tokyo",
            answer: InlineAnswer::new(IntentKind::SystemSettings, "06:39 JST", ""),
        };
        let chained = ChainedInlineSource::new(math, clock);
        let lookup = InlineAnswerLookup::new(Intents::new(), chained);

        let math_res = lookup.resolve("42 * 13");
        let top = math_res.top().expect("top inline answer");
        assert_eq!(top.label_text().as_str(), "calc 42 * 13 = 546");
        assert_eq!(
            top.label_for(&crate::language::GermanPack::new()).as_str(),
            "rechner 42 * 13 = 546"
        );
        assert_eq!(top.category(), "Instant Answer");
        assert!(matches!(
            top.action(),
            ResolvedAction::InlineAnswer(a)
                if a.intent() == IntentKind::CalculatorOpen && a.payload() == "42 * 13"
        ));
        assert!(!math_res
            .iter()
            .any(|p| p.action() == ResolvedAction::BuiltIn(IntentKind::CalculatorOpen)));

        let clock_res = lookup.resolve("time tokyo");
        assert_eq!(clock_res.top().unwrap().label_text().as_str(), "06:39 JST");

        let plain = lookup.resolve("calc");
        assert_eq!(
            plain.top().unwrap().action(),
            ResolvedAction::BuiltIn(IntentKind::CalculatorOpen)
        );
    }

    #[test]
    fn app_command_lookup_resolves_standard_verbs_per_language_without_false_friends() {
        use crate::language::GermanPack;

        const COMMANDS: [AppCommandSpec; 4] = [
            AppCommandSpec::verb(1, StandardVerb::Undo, "U"),
            AppCommandSpec::verb(17, StandardVerb::Bold, "B"),
            AppCommandSpec::verb(22, StandardVerb::Save, "F"),
            AppCommandSpec::verb(23, StandardVerb::PreviousVersion, ""),
        ];

        // German language pack: "rückgängig" -> "Rückgängig", "fett" -> "Fett",
        // and German word "bald" MUST NOT trigger Bold!
        let de_lookup = AppCommandLookup::for_language(
            FakeIntentLookup::new(ProposalList::empty()),
            7,
            &COMMANDS,
            GermanPack::new(),
        );
        let de_undo = de_lookup.resolve("rückgängig");
        let top = de_undo.top().expect("german undo match");
        assert_eq!(top.label_text().as_str(), "Rückgängig");
        assert_eq!(top.category(), "App Command");
        assert_eq!(top.shortcut_badge(), Some("U"));
        assert!(matches!(
            top.action(),
            ResolvedAction::AppCommand {
                task_id: 7,
                action_id: 1,
                ..
            }
        ));

        let de_bold = de_lookup.resolve("fett");
        let bold_top = de_bold.top().expect("german bold match");
        assert_eq!(bold_top.label_text().as_str(), "Fett");
        assert_eq!(bold_top.shortcut_badge(), Some("B"));

        let de_save = de_lookup.resolve("speichern");
        let save_top = de_save.top().expect("german save match");
        assert_eq!(save_top.label_text().as_str(), "Speichern");
        assert_eq!(save_top.shortcut_badge(), Some("F"));

        let de_prev = de_lookup.resolve("vorherige version");
        assert_eq!(
            de_prev
                .top()
                .expect("german previous version")
                .label_text()
                .as_str(),
            "Vorherige Version"
        );

        // False-friend regression: "bald" (German "soon") must NOT match Bold!
        assert!(de_lookup.resolve("bald").is_empty());

        // English language pack: "undo" -> "Undo", "bold" -> "Bold", "save" -> "Save".
        let en_lookup =
            AppCommandLookup::new(FakeIntentLookup::new(ProposalList::empty()), 7, &COMMANDS);
        let en_undo = en_lookup.resolve("undo");
        assert_eq!(en_undo.top().unwrap().label_text().as_str(), "Undo");
        let en_bold = en_lookup.resolve("bold");
        assert_eq!(en_bold.top().unwrap().label_text().as_str(), "Bold");
        let en_save = en_lookup.resolve("save");
        assert_eq!(en_save.top().unwrap().label_text().as_str(), "Save");
        assert_eq!(en_save.top().unwrap().shortcut_badge(), Some("F"));
        let en_prev = en_lookup.resolve("previous version");
        assert_eq!(
            en_prev
                .top()
                .expect("english previous version")
                .label_text()
                .as_str(),
            "Previous Version"
        );
        assert!(en_lookup.resolve("speichern").is_empty());
        assert!(en_lookup.resolve("fett").is_empty());

        // QuickActionLookup is also strictly language-pure ("heller" does not fire in EN).
        let en_quick = QuickActionLookup::new(FakeIntentLookup::new(ProposalList::empty()));
        assert!(en_quick.resolve("heller").is_empty());
        assert_eq!(
            en_quick.resolve("brighter").top().unwrap().action(),
            ResolvedAction::QuickSystem(QuickAction::BrightnessUp)
        );
        let de_quick = QuickActionLookup::for_language(
            FakeIntentLookup::new(ProposalList::empty()),
            GermanPack::new(),
        );
        assert_eq!(
            de_quick.resolve("heller").top().unwrap().action(),
            ResolvedAction::QuickSystem(QuickAction::BrightnessUp)
        );
        assert_eq!(
            de_quick
                .resolve("heller")
                .top()
                .unwrap()
                .label_for(&GermanPack::new())
                .as_str(),
            "Heller"
        );

        // Empty query delegates cleanly to origin without returning commands.
        assert!(en_lookup.resolve("   ").is_empty());
    }

    #[test]
    fn os_wide_tagging_strict_hashtag_filter_and_content_library_work_across_all_kinds() {
        use crate::language::GermanPack;
        use badger_storage::{
            ContentCatalog, ContentHash, ContentKind, ContentRecord, ContentTag, ContentTitle,
        };

        let mut catalog = ContentCatalog::<8>::empty();
        let note_hash = ContentHash::of(b"einkauf");
        let photo_hash = ContentHash::of(b"strand-jpg");
        let sheet_hash = ContentHash::of(b"budget-2026");

        let privat = ContentTag::parse("privat").unwrap();
        let arbeit = ContentTag::parse("arbeit").unwrap();

        let note_rec = ContentRecord::new(
            note_hash,
            ContentKind::Note,
            ContentTitle::parse("Einkaufsliste").unwrap(),
        )
        .with_tag(privat)
        .unwrap();
        let photo_rec = ContentRecord::new(
            photo_hash,
            ContentKind::Photo,
            ContentTitle::parse("Urlaubsfoto").unwrap(),
        )
        .with_tag(privat)
        .unwrap();
        let sheet_rec = ContentRecord::new(
            sheet_hash,
            ContentKind::Spreadsheet,
            ContentTitle::parse("Steuer").unwrap(),
        )
        .with_tag(arbeit)
        .unwrap();

        catalog = catalog.with_record(note_rec).unwrap();
        catalog = catalog.with_record(photo_rec).unwrap();
        catalog = catalog.with_record(sheet_rec).unwrap();

        let engine = Intents::for_language(GermanPack::new());
        let search = ContentSearchLookup::new(&engine, &catalog);

        // 1. Strict `#tag` filter returns ONLY matching items across ALL file types (Note + Photo).
        let privat_hits = search.resolve("#privat");
        let opened: [Option<ContentHash>; 4] = [
            privat_hits.get(0).and_then(|p| match p.action() {
                ResolvedAction::OpenContent { hash, .. } => Some(hash),
                _ => None,
            }),
            privat_hits.get(1).and_then(|p| match p.action() {
                ResolvedAction::OpenContent { hash, .. } => Some(hash),
                _ => None,
            }),
            privat_hits.get(2).and_then(|p| match p.action() {
                ResolvedAction::OpenContent { hash, .. } => Some(hash),
                _ => None,
            }),
            privat_hits.get(3).and_then(|p| match p.action() {
                ResolvedAction::OpenContent { hash, .. } => Some(hash),
                _ => None,
            }),
        ];
        assert!(opened.contains(&Some(note_hash)));
        assert!(opened.contains(&Some(photo_hash)));
        assert!(!opened.contains(&Some(sheet_hash)));

        // 2. Multilingual ContentKind search matches "notiz" and "foto" without redundant tags!
        let foto_hits = search.resolve("foto");
        assert!(matches!(
            foto_hits.top().unwrap().action(),
            ResolvedAction::OpenContent { hash, kind: ContentKind::Photo, .. } if hash == photo_hash
        ));

        // 3. ContentLibrary built-in intent resolves in both DE ("dateien") and EN ("files").
        assert_eq!(
            engine.resolve("dateien").top().unwrap().action(),
            ResolvedAction::BuiltIn(IntentKind::ContentLibrary)
        );
        let en_engine = Intents::new();
        assert_eq!(
            en_engine.resolve("files").top().unwrap().action(),
            ResolvedAction::BuiltIn(IntentKind::ContentLibrary)
        );

        // 4. TagContentLookup works identically on ANY ContentKind (here: Photo!).
        let saved_photo = ContentTarget::Saved(photo_hash);
        let tagger = TagContentLookup::new(search, Some(saved_photo), &catalog);
        // Bare `"tag "` suggests existing unattached catalog tags (`#arbeit`).
        let suggested = tagger.resolve("tag ");
        assert_eq!(
            suggested.top().unwrap().action(),
            ResolvedAction::TagContent {
                target: saved_photo,
                edit: TagEdit::Attach(arbeit),
            }
        );

        let add_hit = tagger.resolve("tag bücher");
        assert_eq!(
            add_hit.top().unwrap().action(),
            ResolvedAction::TagContent {
                target: saved_photo,
                edit: TagEdit::Attach(ContentTag::parse("buecher").unwrap()),
            }
        );
        assert_eq!(
            add_hit
                .top()
                .unwrap()
                .label_for(&GermanPack::new())
                .as_str(),
            "Tag hinzufügen: #buecher"
        );
        // Existing tag toggles to Detach via the same single `tag <name>` command.
        let toggle_hit = tagger.resolve("tag privat");
        assert_eq!(
            toggle_hit.top().unwrap().action(),
            ResolvedAction::TagContent {
                target: saved_photo,
                edit: TagEdit::Detach(privat),
            }
        );
        assert_eq!(
            toggle_hit
                .top()
                .unwrap()
                .label_for(&GermanPack::new())
                .as_str(),
            "Tag entfernen: #privat"
        );

        // 5. Replacing mode (entered by selecting an existing tag chip) proposes atomic Replace!
        let replacer = TagContentLookup::replacing(
            ContentSearchLookup::new(engine, &catalog),
            Some(saved_photo),
            privat,
            &catalog,
        );
        let replace_hit = replacer.resolve("tag urlaub");
        let urlaub = ContentTag::parse("urlaub").unwrap();
        assert_eq!(
            replace_hit.top().unwrap().action(),
            ResolvedAction::TagContent {
                target: saved_photo,
                edit: TagEdit::Replace {
                    from: privat,
                    to: urlaub,
                },
            }
        );
        assert_eq!(
            replace_hit
                .top()
                .unwrap()
                .label_for(&GermanPack::new())
                .as_str(),
            "Tag ändern: #privat -> #urlaub"
        );
        // Confirming the original tag in replacing mode still cleanly offers Detach.
        assert_eq!(
            replacer.resolve("tag privat").top().unwrap().action(),
            ResolvedAction::TagContent {
                target: saved_photo,
                edit: TagEdit::Detach(privat),
            }
        );

        // 6. RenameContentLookup pins a user-chosen title in DE (`titel ...`) and EN (`title ...`),
        //    while rejecting German `titel` in English mode.
        let de_pack = GermanPack::new();
        let renamer = RenameContentLookup::for_language(
            ContentSearchLookup::new(engine, &catalog),
            Some(saved_photo),
            &catalog,
            &de_pack,
        );
        let renamed = renamer.resolve("titel Sommerurlaub 2026");
        assert_eq!(
            renamed.top().unwrap().action(),
            ResolvedAction::RenameContent {
                target: saved_photo,
                title: ContentTitle::parse("Sommerurlaub 2026").unwrap(),
            }
        );
        assert_eq!(
            renamed
                .top()
                .unwrap()
                .label_for(&GermanPack::new())
                .as_str(),
            "Umbenennen: Sommerurlaub 2026"
        );
        let en_renamer = RenameContentLookup::new(
            ContentSearchLookup::new(Intents::new(), &catalog),
            Some(saved_photo),
            &catalog,
        );
        assert!(!matches!(
            en_renamer
                .resolve("titel Sommerurlaub")
                .top()
                .unwrap()
                .action(),
            ResolvedAction::RenameContent { .. }
        ));

        // 7. Unsaved document drafts (`ContentTarget::Draft`) also resolve rename & tag commands
        //    immediately so users never hit a "ghost file" wall before first save.
        let draft = ContentTarget::Draft(7);
        let draft_tagger = TagContentLookup::new(
            ContentSearchLookup::new(engine, &catalog),
            Some(draft),
            &catalog,
        );
        assert_eq!(
            draft_tagger.resolve("tag arbeit").top().unwrap().action(),
            ResolvedAction::TagContent {
                target: draft,
                edit: TagEdit::Attach(arbeit),
            }
        );
        let draft_renamer = RenameContentLookup::new(draft_tagger, Some(draft), &catalog);
        assert_eq!(
            draft_renamer.resolve("title foo").top().unwrap().action(),
            ResolvedAction::RenameContent {
                target: draft,
                title: ContentTitle::parse("foo").unwrap(),
            }
        );
    }

    #[test]
    fn empty_query_surfaces_recent_saved_files_and_keeps_content_library_reachable() {
        use crate::language::GermanPack;
        use badger_storage::{
            ContentCatalog, ContentHash, ContentKind, ContentRecord, ContentTitle,
        };

        // 1. Empty catalog falls through directly to starter defaults (including ContentLibrary).
        let mut engine = Intents::for_language(GermanPack::new());
        let empty_catalog = ContentCatalog::<8>::empty();
        let empty_search = ContentSearchLookup::new(&engine, &empty_catalog);
        let cold = empty_search.resolve("");
        assert_eq!(
            cold.get(0).unwrap().action(),
            ResolvedAction::BuiltIn(IntentKind::NoteCreate)
        );
        assert_eq!(
            cold.get(1).unwrap().action(),
            ResolvedAction::BuiltIn(IntentKind::ContentLibrary)
        );

        // 2. One saved text note surfaces immediately at rank #1 with localized German label.
        let note1_hash = ContentHash::of(b"einkaufsliste");
        let note2_hash = ContentHash::of(b"reiseplan");
        let note3_hash = ContentHash::of(b"tagebuch");
        let mut catalog = ContentCatalog::<8>::empty()
            .with_record(ContentRecord::new(
                note1_hash,
                ContentKind::Note,
                ContentTitle::parse("Einkaufsliste").unwrap(),
            ))
            .unwrap();

        let one_file = ContentSearchLookup::new(&engine, &catalog).resolve("");
        assert_eq!(one_file.len(), MAX_SUGGESTIONS);
        assert!(matches!(
            one_file.get(0).unwrap().action(),
            ResolvedAction::OpenContent { hash, kind: ContentKind::Note, .. } if hash == note1_hash
        ));
        assert_eq!(
            one_file
                .get(0)
                .unwrap()
                .label_for(&GermanPack::new())
                .as_str(),
            "Öffnen: Einkaufsliste"
        );
        assert_eq!(
            one_file.get(1).unwrap().action(),
            ResolvedAction::BuiltIn(IntentKind::NoteCreate)
        );
        assert_eq!(
            one_file.get(2).unwrap().action(),
            ResolvedAction::BuiltIn(IntentKind::ContentLibrary)
        );

        // 3. With 3 saved files and heavy frecency on Spreadsheet/Calc, the 2 newest files stay at
        //    #1/#2 and ContentLibrary ("Alle Dateien & Tags") stays reachable at #4 for older files.
        catalog = catalog
            .with_record(ContentRecord::new(
                note2_hash,
                ContentKind::Note,
                ContentTitle::parse("Reiseplan").unwrap(),
            ))
            .unwrap()
            .with_record(ContentRecord::new(
                note3_hash,
                ContentKind::Note,
                ContentTitle::parse("Tagebuch").unwrap(),
            ))
            .unwrap();
        for _ in 0..3 {
            engine.record_selection("tabelle", IntentKind::SpreadsheetCreate);
            engine.record_selection("rechner", IntentKind::CalculatorOpen);
        }

        let many = ContentSearchLookup::new(&engine, &catalog).resolve("   ");
        assert_eq!(many.len(), MAX_SUGGESTIONS);
        assert!(matches!(
            many.get(0).unwrap().action(),
            ResolvedAction::OpenContent { hash, .. } if hash == note3_hash
        ));
        assert!(matches!(
            many.get(1).unwrap().action(),
            ResolvedAction::OpenContent { hash, .. } if hash == note2_hash
        ));
        assert_eq!(
            many.get(2).unwrap().action(),
            ResolvedAction::BuiltIn(IntentKind::SpreadsheetCreate)
        );
        assert_eq!(
            many.get(3).unwrap().action(),
            ResolvedAction::BuiltIn(IntentKind::ContentLibrary)
        );

        // 4. Even when ALL 4 other local intents have high frecency (pushing ContentLibrary out
        //    of `base`), having > 2 unopened saved files STILL guarantees ContentLibrary at slot #4.
        for _ in 0..4 {
            engine.record_selection("notiz", IntentKind::NoteCreate);
            engine.record_selection("einstellungen", IntentKind::SystemSettings);
        }
        assert!(engine
            .rank("")
            .iter()
            .all(|s| s.intent() != IntentKind::ContentLibrary));
        let guaranteed = ContentSearchLookup::new(&engine, &catalog).resolve("");
        assert_eq!(
            guaranteed.get(3).unwrap().action(),
            ResolvedAction::BuiltIn(IntentKind::ContentLibrary)
        );

        // 5. Currently open files are excluded from empty-query recent suggestions (never
        //    proposing to reopen a file already open in the workspace), while still searchable
        //    by explicit query.
        let open = [note3_hash];
        let with_newest_open = ContentSearchLookup::with_open_hashes(&engine, &catalog, &open);
        let filtered = with_newest_open.resolve("");
        assert!(matches!(
            filtered.get(0).unwrap().action(),
            ResolvedAction::OpenContent { hash, .. } if hash == note2_hash
        ));
        assert!(matches!(
            filtered.get(1).unwrap().action(),
            ResolvedAction::OpenContent { hash, .. } if hash == note1_hash
        ));
        // Explicit query still finds the open file cleanly.
        assert!(matches!(
            with_newest_open.resolve("tagebuch").top().unwrap().action(),
            ResolvedAction::OpenContent { hash, .. } if hash == note3_hash
        ));
        // When every saved file is already open, empty query falls back directly to `base`.
        let all_open = ContentSearchLookup::with_open_hashes(
            &engine,
            &catalog,
            &[note1_hash, note2_hash, note3_hash],
        )
        .resolve("");
        assert!(all_open
            .iter()
            .all(|p| !matches!(p.action(), ResolvedAction::OpenContent { .. })));

        // 6. Wrapping an empty FakeIntentLookup surfaces only recent saved files without inventing built-ins.
        let bare = ContentSearchLookup::new(FakeIntentLookup::new(ProposalList::empty()), &catalog)
            .resolve("");
        assert_eq!(bare.len(), 2);
        assert!(matches!(
            bare.get(0).unwrap().action(),
            ResolvedAction::OpenContent { hash, .. } if hash == note3_hash
        ));
    }

    #[test]
    fn intent_command_lookup_handles_web_fulltext_search_calc_and_self_teaching_proposals() {
        use crate::language::{EnglishPack, GermanPack};
        use badger_storage::{
            ContentCatalog, ContentHash, ContentKind, ContentRecord, ContentTitle,
        };

        struct FakeCalc;
        impl InlineAnswerSource for FakeCalc {
            fn answer(&self, query: &str) -> Option<InlineAnswer> {
                if query.trim() == "42 * 13" {
                    Some(InlineAnswer::new(
                        IntentKind::CalculatorOpen,
                        "= 546",
                        "42 * 13",
                    ))
                } else {
                    None
                }
            }
        }

        let code_hash = ContentHash::of(b"//headline\nfn main() {}");
        let letter_hash = ContentHash::of(b"Hallo Max,\nTermin beim Steuerberater im Buero");
        let catalog = ContentCatalog::<8>::empty()
            .with_record(ContentRecord::new(
                code_hash,
                ContentKind::Note,
                ContentTitle::parse("Rust Snippet").unwrap(),
            ))
            .unwrap()
            .with_record(ContentRecord::new(
                letter_hash,
                ContentKind::Note,
                ContentTitle::parse("Hallo Max").unwrap(),
            ))
            .unwrap();

        let mut bodies = FakeBodySearch::<4>::new();
        bodies.insert(code_hash, "//headline\nfn main() {}");
        bodies.insert(letter_hash, "Hallo Max,\nTermin beim Steuerberater im Büro");

        // German mode: English defaults (`search`, `web`, `calc`) AND German aliases (`suche`, `rechner`) work.
        let de_pack = GermanPack::new();
        let de_engine = InlineAnswerLookup::new(Intents::for_language(de_pack), FakeCalc);
        let de_content = ContentSearchLookup::new(&de_engine, &catalog);
        let de_cmds = IntentCommandLookup::for_language(&de_content, &catalog, &bodies, &de_pack);

        // 1. `search //headline` finds exact punctuation in file body with zero command collisions!
        let headline = de_cmds.resolve("search //headline");
        assert!(matches!(
            headline.top().unwrap().action(),
            ResolvedAction::OpenContent { hash, .. } if hash == code_hash
        ));
        // 2. German alias `suche buero` matches umlaut `"Büro"` inside body offline (never WebSearch).
        let umlaut = de_cmds.resolve("suche buero");
        assert!(matches!(
            umlaut.top().unwrap().action(),
            ResolvedAction::OpenContent { hash, .. } if hash == letter_hash
        ));
        assert!(umlaut.iter().all(|p| !p.is_web()));
        // 3. `web notiz` explicitly forces WebQuery("notiz") even though "notiz" is a local intent.
        let explicit_web = de_cmds.resolve("web notiz");
        assert_eq!(
            explicit_web.top().unwrap().action(),
            ResolvedAction::WebQuery(FixedStr::from_str_truncating("notiz"))
        );
        assert_eq!(
            explicit_web.top().unwrap().label_for(&de_pack).as_str(),
            "web notiz"
        );
        // 4. `rechner 42 * 13` and `calc 42 * 13` both evaluate in DE and display `rechner 42 * 13 = 546`.
        let de_calc_alias = de_cmds.resolve("rechner 42 * 13");
        assert_eq!(
            de_calc_alias.top().unwrap().label_for(&de_pack).as_str(),
            "rechner 42 * 13 = 546"
        );
        let de_calc_default = de_cmds.resolve("calc 42 * 13");
        assert_eq!(
            de_calc_default.top().unwrap().label_for(&de_pack).as_str(),
            "rechner 42 * 13 = 546"
        );
        // 5. Plain query `"Steuerberater"` (not in title) offers self-teaching `web Steuerberater`
        //    at #1 and `suche Steuerberater` at #2!
        let plain = de_cmds.resolve("Steuerberater");
        assert_eq!(
            plain.get(0).unwrap().label_for(&de_pack).as_str(),
            "web Steuerberater"
        );
        assert_eq!(
            plain.get(1).unwrap().action(),
            ResolvedAction::SearchFiles(FixedStr::from_str_truncating("Steuerberater"))
        );
        assert_eq!(
            plain.get(1).unwrap().label_for(&de_pack).as_str(),
            "suche Steuerberater"
        );

        // 6. Language purity in English mode: `suche` and `rechner` are NOT active commands in EN,
        //    while English defaults `search`, `web`, `calc` work and display English canonical names.
        let en_pack = EnglishPack::new();
        let en_engine = InlineAnswerLookup::new(Intents::for_language(en_pack), FakeCalc);
        let en_content = ContentSearchLookup::new(&en_engine, &catalog);
        let en_cmds = IntentCommandLookup::for_language(&en_content, &catalog, &bodies, &en_pack);

        assert!(matches!(
            en_cmds.resolve("search //headline").top().unwrap().action(),
            ResolvedAction::OpenContent { hash, .. } if hash == code_hash
        ));
        assert!(matches!(
            en_cmds.resolve("suche buero").top().unwrap().action(),
            ResolvedAction::WebQuery(_)
        ));
        assert_eq!(
            en_cmds
                .resolve("42 * 13")
                .top()
                .unwrap()
                .label_for(&en_pack)
                .as_str(),
            "calc 42 * 13 = 546"
        );
        assert_eq!(
            en_cmds
                .resolve("Steuerberater")
                .get(1)
                .unwrap()
                .label_for(&en_pack)
                .as_str(),
            "search Steuerberater"
        );
    }
}
