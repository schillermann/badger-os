//! Polymorphic Intent Search prompt grammar (`R14`/`R15`): recognizes active parameterized
//! commands with universal English defaults (`web`, `search`, `calc`, `tag`, `title`/`rename`)
//! and per-language aliases supplied by [`CommandVocabulary`] (e.g. German `suche`, `rechner`,
//! `titel`, `umbenennen`).

use badger_storage::ContentTag;

use crate::language::{CommandVocabulary, LanguagePack};

/// Semantic category of a recognized parameterized Intent command.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PromptCommandKind {
    /// Pin or change the display title of the focused saved object (`title`, `rename`; DE `titel`,
    /// `umbenennen`).
    Rename,
    /// Attach, detach, or replace a flat tag on the focused saved object (`tag`).
    Tag,
    /// Full-text + metadata search strictly across local saved files (`search`; DE `suche`).
    Search,
    /// Explicit isolated external web search (`web`).
    Web,
    /// Explicit inline calculator evaluation (`calc`; DE `rechner`).
    Calc,
}

impl PromptCommandKind {
    /// Canonical English default command token (always recognized in every language).
    #[must_use]
    pub const fn default_token(self) -> &'static str {
        match self {
            Self::Rename => "title",
            Self::Tag => "tag",
            Self::Search => "search",
            Self::Web => "web",
            Self::Calc => "calc",
        }
    }

    /// Universal English default tokens accepted in every language regardless of active locale.
    #[must_use]
    pub const fn default_tokens(self) -> &'static [&'static str] {
        match self {
            Self::Rename => &["title", "rename"],
            Self::Tag => &["tag"],
            Self::Search => &["search"],
            Self::Web => &["web"],
            Self::Calc => &["calc"],
        }
    }

    /// Localized parameter placeholder displayed while the argument following the command token
    /// is still empty.
    #[must_use]
    pub fn placeholder_for<P: LanguagePack>(self, pack: &P) -> &'static str {
        let prefixes = pack.proposal_prefixes();
        match self {
            Self::Rename => prefixes.rename_placeholder(),
            Self::Tag => prefixes.tag_placeholder(),
            Self::Search => prefixes.search_placeholder(),
            Self::Web => prefixes.web_placeholder(),
            Self::Calc => prefixes.calc_placeholder(),
        }
    }
}

/// Immutable value object representing a recognized leading command token and its raw parameter
/// slice (3 cohesive fields, code-free primary constructor).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommandInvocation<'a> {
    kind: PromptCommandKind,
    token: &'a str,
    argument: &'a str,
}

impl<'a> CommandInvocation<'a> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(kind: PromptCommandKind, token: &'a str, argument: &'a str) -> Self {
        Self {
            kind,
            token,
            argument,
        }
    }

    /// Semantic category of the command.
    #[must_use]
    pub const fn kind(self) -> PromptCommandKind {
        self.kind
    }

    /// Exact command word typed by the user (e.g. `"title"`, `"titel"`, `"rename"`, `"tag"`).
    #[must_use]
    pub const fn token(self) -> &'a str {
        self.token
    }

    /// Raw parameter text following the separator whitespace (empty while no parameter has been
    /// typed yet; preserves trailing spaces while composing multi-word parameters).
    #[must_use]
    pub const fn argument(self) -> &'a str {
        self.argument
    }

    /// Localized parameter placeholder shown while `argument` is empty.
    #[must_use]
    pub fn placeholder_for<P: LanguagePack>(self, pack: &P) -> &'static str {
        self.kind.placeholder_for(pack)
    }
}

/// Structured view of an Intent Search input: either plain free-text or an active command badge
/// paired with its parameter slice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IntentPrompt<'a> {
    /// Free-text search, calculation, or partial word prior to a command separator.
    Plain(&'a str),
    /// Recognized parameterized command plus its argument slice.
    Command(CommandInvocation<'a>),
}

impl<'a> IntentPrompt<'a> {
    /// Evaluates `query` through `grammar`, producing [`Self::Command`] only when an active
    /// command followed by whitespace is recognized.
    #[must_use]
    pub fn recognize(query: &'a str, grammar: &dyn PromptGrammar) -> Self {
        match grammar.recognize(query) {
            Some(invocation) => Self::Command(invocation),
            None => Self::Plain(query),
        }
    }

    /// Returns the recognized [`CommandInvocation`] when this prompt represents a command.
    #[must_use]
    pub const fn command(self) -> Option<CommandInvocation<'a>> {
        match self {
            Self::Plain(_) => None,
            Self::Command(cmd) => Some(cmd),
        }
    }

    /// Returns `true` when this prompt carries no command and no text.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        match self {
            Self::Plain(text) => text.is_empty(),
            Self::Command(_) => false,
        }
    }
}

/// Minimal 1-method, dyn-compatible (`R15`) polymorphic contract recognizing whether an Intent
/// Search query begins with an active parameterized command.
pub trait PromptGrammar {
    /// Recognizes a leading command token plus its parameter slice in `query`.
    fn recognize<'a>(&self, query: &'a str) -> Option<CommandInvocation<'a>>;
}

impl<G: PromptGrammar + ?Sized> PromptGrammar for &G {
    fn recognize<'a>(&self, query: &'a str) -> Option<CommandInvocation<'a>> {
        (**self).recognize(query)
    }
}

/// Null-object [`PromptGrammar`] recognizing no commands (used when no command target is focused,
/// keeping ordinary queries like `"title song"` as plain text).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NoCommands;

impl PromptGrammar for NoCommands {
    fn recognize<'a>(&self, _query: &'a str) -> Option<CommandInvocation<'a>> {
        None
    }
}

/// Internal immutable view splitting a query into `(leading_token, parameter_slice)` only when
/// separator whitespace follows the first token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SplitCommand<'a> {
    token: &'a str,
    argument: &'a str,
}

impl<'a> SplitCommand<'a> {
    fn parse(query: &'a str) -> Option<Self> {
        let trimmed_start = query.trim_start();
        let split_pos = trimmed_start.find(char::is_whitespace)?;
        Some(Self {
            token: &trimmed_start[..split_pos],
            argument: trimmed_start[split_pos..].trim_start(),
        })
    }
}

/// Internal immutable [`PromptGrammar`] matching universal English defaults plus active-language
/// aliases from [`CommandVocabulary`] followed by separator whitespace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct VocabularyCommand {
    kind: PromptCommandKind,
    vocab: CommandVocabulary,
}

impl VocabularyCommand {
    const fn new(kind: PromptCommandKind, vocab: CommandVocabulary) -> Self {
        Self { kind, vocab }
    }
}

impl PromptGrammar for VocabularyCommand {
    fn recognize<'a>(&self, query: &'a str) -> Option<CommandInvocation<'a>> {
        let split = SplitCommand::parse(query)?;
        if !self.vocab.matches(self.kind, split.token) {
            return None;
        }
        Some(CommandInvocation::new(
            self.kind,
            split.token,
            split.argument,
        ))
    }
}

/// Immutable [`PromptGrammar`] for OS-wide content title pinning (`title`/`rename` + active-language
/// aliases).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenameCommand {
    vocab: CommandVocabulary,
}

impl RenameCommand {
    /// Code-free primary constructor using `vocab`.
    #[must_use]
    pub const fn with_vocabulary(vocab: CommandVocabulary) -> Self {
        Self { vocab }
    }

    /// Secondary constructor using English default commands only.
    #[must_use]
    pub const fn new() -> Self {
        Self::with_vocabulary(CommandVocabulary::english())
    }

    /// Secondary constructor bound to `pack`'s active command vocabulary.
    #[must_use]
    pub fn for_language<P: LanguagePack>(pack: &P) -> Self {
        Self::with_vocabulary(pack.command_vocabulary())
    }
}

impl Default for RenameCommand {
    fn default() -> Self {
        Self::new()
    }
}

impl PromptGrammar for RenameCommand {
    fn recognize<'a>(&self, query: &'a str) -> Option<CommandInvocation<'a>> {
        VocabularyCommand::new(PromptCommandKind::Rename, self.vocab).recognize(query)
    }
}

/// Immutable [`PromptGrammar`] for OS-wide content tagging (`tag` + active-language aliases).
///
/// Rejects multi-word non-tag phrases (such as German `"tag am meer"`) so natural-language queries
/// beginning with `"tag"` never trigger a bogus `[TAG]` command badge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TagCommand {
    vocab: CommandVocabulary,
}

impl TagCommand {
    /// Code-free primary constructor using `vocab`.
    #[must_use]
    pub const fn with_vocabulary(vocab: CommandVocabulary) -> Self {
        Self { vocab }
    }

    /// Secondary constructor using English default commands only.
    #[must_use]
    pub const fn new() -> Self {
        Self::with_vocabulary(CommandVocabulary::english())
    }

    /// Secondary constructor bound to `pack`'s active command vocabulary.
    #[must_use]
    pub fn for_language<P: LanguagePack>(pack: &P) -> Self {
        Self::with_vocabulary(pack.command_vocabulary())
    }
}

impl Default for TagCommand {
    fn default() -> Self {
        Self::new()
    }
}

impl PromptGrammar for TagCommand {
    fn recognize<'a>(&self, query: &'a str) -> Option<CommandInvocation<'a>> {
        let invocation =
            VocabularyCommand::new(PromptCommandKind::Tag, self.vocab).recognize(query)?;
        let arg = invocation.argument().trim();
        if !arg.is_empty() && ContentTag::parse_normalized(arg).is_err() {
            return None;
        }
        Some(invocation)
    }
}

/// Immutable [`PromptGrammar`] for offline full-text + metadata file search (`search` + active
/// language aliases such as German `suche`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchCommand {
    vocab: CommandVocabulary,
}

impl SearchCommand {
    /// Code-free primary constructor using `vocab`.
    #[must_use]
    pub const fn with_vocabulary(vocab: CommandVocabulary) -> Self {
        Self { vocab }
    }

    /// Secondary constructor using English default commands only.
    #[must_use]
    pub const fn new() -> Self {
        Self::with_vocabulary(CommandVocabulary::english())
    }

    /// Secondary constructor bound to `pack`'s active command vocabulary.
    #[must_use]
    pub fn for_language<P: LanguagePack>(pack: &P) -> Self {
        Self::with_vocabulary(pack.command_vocabulary())
    }
}

impl Default for SearchCommand {
    fn default() -> Self {
        Self::new()
    }
}

impl PromptGrammar for SearchCommand {
    fn recognize<'a>(&self, query: &'a str) -> Option<CommandInvocation<'a>> {
        VocabularyCommand::new(PromptCommandKind::Search, self.vocab).recognize(query)
    }
}

/// Immutable [`PromptGrammar`] for explicit isolated external web search (`web` + active-language
/// aliases).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WebCommand {
    vocab: CommandVocabulary,
}

impl WebCommand {
    /// Code-free primary constructor using `vocab`.
    #[must_use]
    pub const fn with_vocabulary(vocab: CommandVocabulary) -> Self {
        Self { vocab }
    }

    /// Secondary constructor using English default commands only.
    #[must_use]
    pub const fn new() -> Self {
        Self::with_vocabulary(CommandVocabulary::english())
    }

    /// Secondary constructor bound to `pack`'s active command vocabulary.
    #[must_use]
    pub fn for_language<P: LanguagePack>(pack: &P) -> Self {
        Self::with_vocabulary(pack.command_vocabulary())
    }
}

impl Default for WebCommand {
    fn default() -> Self {
        Self::new()
    }
}

impl PromptGrammar for WebCommand {
    fn recognize<'a>(&self, query: &'a str) -> Option<CommandInvocation<'a>> {
        VocabularyCommand::new(PromptCommandKind::Web, self.vocab).recognize(query)
    }
}

/// Immutable [`PromptGrammar`] for explicit inline calculator evaluation (`calc` + active-language
/// aliases such as German `rechner`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CalcCommand {
    vocab: CommandVocabulary,
}

impl CalcCommand {
    /// Code-free primary constructor using `vocab`.
    #[must_use]
    pub const fn with_vocabulary(vocab: CommandVocabulary) -> Self {
        Self { vocab }
    }

    /// Secondary constructor using English default commands only.
    #[must_use]
    pub const fn new() -> Self {
        Self::with_vocabulary(CommandVocabulary::english())
    }

    /// Secondary constructor bound to `pack`'s active command vocabulary.
    #[must_use]
    pub fn for_language<P: LanguagePack>(pack: &P) -> Self {
        Self::with_vocabulary(pack.command_vocabulary())
    }
}

impl Default for CalcCommand {
    fn default() -> Self {
        Self::new()
    }
}

impl PromptGrammar for CalcCommand {
    fn recognize<'a>(&self, query: &'a str) -> Option<CommandInvocation<'a>> {
        VocabularyCommand::new(PromptCommandKind::Calc, self.vocab).recognize(query)
    }
}

/// Named [`PromptGrammar`] envelope (`R15`) recognizing global Intent commands (`search`, `web`,
/// `calc` + active-language aliases) regardless of focused app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GlobalCommands {
    vocab: CommandVocabulary,
}

impl GlobalCommands {
    /// Code-free primary constructor using `vocab`.
    #[must_use]
    pub const fn with_vocabulary(vocab: CommandVocabulary) -> Self {
        Self { vocab }
    }

    /// Secondary constructor using English default commands only.
    #[must_use]
    pub const fn new() -> Self {
        Self::with_vocabulary(CommandVocabulary::english())
    }

    /// Secondary constructor bound to `pack`'s active command vocabulary.
    #[must_use]
    pub fn for_language<P: LanguagePack>(pack: &P) -> Self {
        Self::with_vocabulary(pack.command_vocabulary())
    }
}

impl Default for GlobalCommands {
    fn default() -> Self {
        Self::new()
    }
}

impl PromptGrammar for GlobalCommands {
    fn recognize<'a>(&self, query: &'a str) -> Option<CommandInvocation<'a>> {
        SearchCommand::with_vocabulary(self.vocab)
            .recognize(query)
            .or_else(|| WebCommand::with_vocabulary(self.vocab).recognize(query))
            .or_else(|| CalcCommand::with_vocabulary(self.vocab).recognize(query))
    }
}

/// Named [`PromptGrammar`] envelope (`R15`) recognizing focused-document commands (`title`/`rename`
/// and `tag` + active-language aliases).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContentCommands {
    vocab: CommandVocabulary,
}

impl ContentCommands {
    /// Code-free primary constructor using `vocab`.
    #[must_use]
    pub const fn with_vocabulary(vocab: CommandVocabulary) -> Self {
        Self { vocab }
    }

    /// Secondary constructor using English default commands only.
    #[must_use]
    pub const fn new() -> Self {
        Self::with_vocabulary(CommandVocabulary::english())
    }

    /// Secondary constructor bound to `pack`'s active command vocabulary.
    #[must_use]
    pub fn for_language<P: LanguagePack>(pack: &P) -> Self {
        Self::with_vocabulary(pack.command_vocabulary())
    }
}

impl Default for ContentCommands {
    fn default() -> Self {
        Self::new()
    }
}

impl PromptGrammar for ContentCommands {
    fn recognize<'a>(&self, query: &'a str) -> Option<CommandInvocation<'a>> {
        RenameCommand::with_vocabulary(self.vocab)
            .recognize(query)
            .or_else(|| TagCommand::with_vocabulary(self.vocab).recognize(query))
    }
}

/// Named [`PromptGrammar`] envelope (`R15`) composing global Intent commands with optional
/// focused-document commands for the active [`LanguagePack`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DesktopCommands {
    vocab: CommandVocabulary,
    allow_content: bool,
}

impl DesktopCommands {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(vocab: CommandVocabulary, allow_content: bool) -> Self {
        Self {
            vocab,
            allow_content,
        }
    }

    /// Secondary constructor recognizing only global commands (`search`, `web`, `calc`).
    #[must_use]
    pub fn global_only<P: LanguagePack>(pack: &P) -> Self {
        Self::new(pack.command_vocabulary(), false)
    }

    /// Secondary constructor recognizing global commands plus focused-document commands (`title`, `tag`).
    #[must_use]
    pub fn with_content<P: LanguagePack>(pack: &P) -> Self {
        Self::new(pack.command_vocabulary(), true)
    }
}

impl PromptGrammar for DesktopCommands {
    fn recognize<'a>(&self, query: &'a str) -> Option<CommandInvocation<'a>> {
        GlobalCommands::with_vocabulary(self.vocab)
            .recognize(query)
            .or_else(|| {
                if self.allow_content {
                    ContentCommands::with_vocabulary(self.vocab).recognize(query)
                } else {
                    None
                }
            })
    }
}

/// Deterministic fake [`PromptGrammar`] recognizing one configured ASCII keyword for host unit
/// tests (`R16`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FakePromptGrammar {
    kind: PromptCommandKind,
    keyword: &'static str,
}

impl FakePromptGrammar {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(kind: PromptCommandKind, keyword: &'static str) -> Self {
        Self { kind, keyword }
    }
}

impl PromptGrammar for FakePromptGrammar {
    fn recognize<'a>(&self, query: &'a str) -> Option<CommandInvocation<'a>> {
        let split = SplitCommand::parse(query)?;
        if !split.token.eq_ignore_ascii_case(self.keyword) {
            return None;
        }
        Some(CommandInvocation::new(
            self.kind,
            split.token,
            split.argument,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::language::{EnglishPack, GermanPack};

    #[test]
    fn recognizes_language_scoped_commands_with_english_defaults_and_rejects_false_friends() {
        let en = DesktopCommands::with_content(&EnglishPack::new());
        let de = DesktopCommands::with_content(&GermanPack::new());

        // Without trailing separator whitespace, partial or full words remain Plain text.
        assert_eq!(
            IntentPrompt::recognize("title", &en),
            IntentPrompt::Plain("title")
        );
        assert_eq!(
            IntentPrompt::recognize("search", &en),
            IntentPrompt::Plain("search")
        );
        assert_eq!(
            IntentPrompt::recognize("web", &en),
            IntentPrompt::Plain("web")
        );
        assert_eq!(
            IntentPrompt::recognize("calc", &en),
            IntentPrompt::Plain("calc")
        );
        assert_eq!(
            IntentPrompt::recognize("tag", &en),
            IntentPrompt::Plain("tag")
        );

        // English defaults work in BOTH English and German packs.
        assert_eq!(
            IntentPrompt::recognize("search //headline", &en),
            IntentPrompt::Command(CommandInvocation::new(
                PromptCommandKind::Search,
                "search",
                "//headline"
            ))
        );
        assert_eq!(
            IntentPrompt::recognize("search //headline", &de),
            IntentPrompt::Command(CommandInvocation::new(
                PromptCommandKind::Search,
                "search",
                "//headline"
            ))
        );
        assert_eq!(
            IntentPrompt::recognize("web pfannkuchen", &de),
            IntentPrompt::Command(CommandInvocation::new(
                PromptCommandKind::Web,
                "web",
                "pfannkuchen"
            ))
        );
        assert_eq!(
            IntentPrompt::recognize("calc 42 * 13", &de),
            IntentPrompt::Command(CommandInvocation::new(
                PromptCommandKind::Calc,
                "calc",
                "42 * 13"
            ))
        );

        // German aliases work strictly in GermanPack and NEVER fire in EnglishPack.
        assert_eq!(
            IntentPrompt::recognize("suche steuerberater", &de),
            IntentPrompt::Command(CommandInvocation::new(
                PromptCommandKind::Search,
                "suche",
                "steuerberater"
            ))
        );
        assert_eq!(
            IntentPrompt::recognize("suche steuerberater", &en),
            IntentPrompt::Plain("suche steuerberater")
        );
        assert_eq!(
            IntentPrompt::recognize("rechner 42 * 13", &de),
            IntentPrompt::Command(CommandInvocation::new(
                PromptCommandKind::Calc,
                "rechner",
                "42 * 13"
            ))
        );
        assert_eq!(
            IntentPrompt::recognize("rechner 42 * 13", &en),
            IntentPrompt::Plain("rechner 42 * 13")
        );
        assert_eq!(
            IntentPrompt::recognize("titel Sommerurlaub ", &de),
            IntentPrompt::Command(CommandInvocation::new(
                PromptCommandKind::Rename,
                "titel",
                "Sommerurlaub "
            ))
        );
        assert_eq!(
            IntentPrompt::recognize("titel Sommerurlaub", &en),
            IntentPrompt::Plain("titel Sommerurlaub")
        );
        assert_eq!(
            IntentPrompt::recognize("umbenennen Entwurf", &de),
            IntentPrompt::Command(CommandInvocation::new(
                PromptCommandKind::Rename,
                "umbenennen",
                "Entwurf"
            ))
        );

        // Tag command accepts empty arg (autocomplete) and valid single-word tags, but rejects
        // multi-word phrases like German `"tag am meer"` so no bogus `[TAG]` badge appears.
        assert_eq!(
            IntentPrompt::recognize("tag ", &de),
            IntentPrompt::Command(CommandInvocation::new(PromptCommandKind::Tag, "tag", ""))
        );
        assert_eq!(
            IntentPrompt::recognize("tag arbeit", &de),
            IntentPrompt::Command(CommandInvocation::new(
                PromptCommandKind::Tag,
                "tag",
                "arbeit"
            ))
        );
        assert_eq!(
            IntentPrompt::recognize("tag am meer", &de),
            IntentPrompt::Plain("tag am meer")
        );

        // Global-only grammar (no document focused) recognizes `search`/`web`/`calc` but keeps
        // `"title song"` and `"tag heuer"` as plain text.
        let global_en = DesktopCommands::global_only(&EnglishPack::new());
        assert_eq!(
            IntentPrompt::recognize("title song", &global_en),
            IntentPrompt::Plain("title song")
        );
        assert_eq!(
            IntentPrompt::recognize("search title song", &global_en),
            IntentPrompt::Command(CommandInvocation::new(
                PromptCommandKind::Search,
                "search",
                "title song"
            ))
        );
    }

    #[test]
    fn no_commands_null_object_keeps_ordinary_queries_plain() {
        let grammar: &dyn PromptGrammar = &NoCommands;
        assert_eq!(
            IntentPrompt::recognize("title song lyrics", grammar),
            IntentPrompt::Plain("title song lyrics")
        );
        assert_eq!(
            IntentPrompt::recognize("tag heuer", grammar),
            IntentPrompt::Plain("tag heuer")
        );
    }

    #[test]
    fn fake_prompt_grammar_and_localized_placeholders_work_deterministically() {
        let fake = FakePromptGrammar::new(PromptCommandKind::Rename, "export");
        let prompt = IntentPrompt::recognize("export report.txt", &fake);
        let cmd = prompt.command().expect("fake command recognized");
        assert_eq!(cmd.token(), "export");
        assert_eq!(cmd.argument(), "report.txt");
        assert_eq!(cmd.placeholder_for(&EnglishPack::new()), "New title");
        assert_eq!(cmd.placeholder_for(&GermanPack::new()), "Neuer Titel");
        assert_eq!(
            PromptCommandKind::Tag.placeholder_for(&EnglishPack::new()),
            "Tag name"
        );
        assert_eq!(
            PromptCommandKind::Tag.placeholder_for(&GermanPack::new()),
            "Tag-Name"
        );
    }
}
