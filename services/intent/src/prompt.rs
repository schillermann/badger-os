//! Polymorphic Intent Search prompt grammar (`R14`/`R15`): recognizes active parameterized
//! commands (`title `, `titel `, `rename `, `umbenennen `, `tag `) without static parser utils,
//! boolean target flags, or duplicated command lists across crates.

use crate::language::LanguagePack;

/// Semantic category of a recognized parameterized Intent command.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PromptCommandKind {
    /// Pin or change the display title of the focused saved object (`title `, `titel `, `rename `,
    /// `umbenennen `).
    Rename,
    /// Attach, detach, or replace a flat tag on the focused saved object (`tag `).
    Tag,
}

impl PromptCommandKind {
    /// Localized parameter placeholder displayed while the argument following the command token
    /// is still empty.
    #[must_use]
    pub fn placeholder_for<P: LanguagePack>(self, pack: &P) -> &'static str {
        let prefixes = pack.proposal_prefixes();
        match self {
            Self::Rename => prefixes.rename_placeholder(),
            Self::Tag => prefixes.tag_placeholder(),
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

/// Internal immutable [`PromptGrammar`] matching any ASCII-case-insensitive keyword from `aliases`
/// followed by whitespace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct KeywordCommand {
    kind: PromptCommandKind,
    aliases: &'static [&'static str],
}

impl KeywordCommand {
    const fn new(kind: PromptCommandKind, aliases: &'static [&'static str]) -> Self {
        Self { kind, aliases }
    }

    fn matches_token(self, token: &str) -> bool {
        self.aliases
            .iter()
            .any(|alias| token.eq_ignore_ascii_case(alias))
    }
}

impl PromptGrammar for KeywordCommand {
    fn recognize<'a>(&self, query: &'a str) -> Option<CommandInvocation<'a>> {
        let split = SplitCommand::parse(query)?;
        if !self.matches_token(split.token) {
            return None;
        }
        Some(CommandInvocation::new(
            self.kind,
            split.token,
            split.argument,
        ))
    }
}

/// Internal [`PromptGrammar`] decorator composing `primary` with `fallback` (encapsulated inside
/// named domain envelopes such as [`ContentCommands`] per `R15`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ChainedGrammar<A, B> {
    primary: A,
    fallback: B,
}

impl<A, B> ChainedGrammar<A, B> {
    const fn new(primary: A, fallback: B) -> Self {
        Self { primary, fallback }
    }
}

impl<A: PromptGrammar, B: PromptGrammar> PromptGrammar for ChainedGrammar<A, B> {
    fn recognize<'a>(&self, query: &'a str) -> Option<CommandInvocation<'a>> {
        self.primary
            .recognize(query)
            .or_else(|| self.fallback.recognize(query))
    }
}

const RENAME_ALIASES: [&str; 4] = ["title", "titel", "rename", "umbenennen"];
const TAG_ALIASES: [&str; 1] = ["tag"];

/// Immutable [`PromptGrammar`] for OS-wide content title pinning (`title `, `titel `, `rename `,
/// `umbenennen `).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RenameCommand;

impl RenameCommand {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl PromptGrammar for RenameCommand {
    fn recognize<'a>(&self, query: &'a str) -> Option<CommandInvocation<'a>> {
        KeywordCommand::new(PromptCommandKind::Rename, &RENAME_ALIASES).recognize(query)
    }
}

/// Immutable [`PromptGrammar`] for OS-wide content tagging (`tag `).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TagCommand;

impl TagCommand {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl PromptGrammar for TagCommand {
    fn recognize<'a>(&self, query: &'a str) -> Option<CommandInvocation<'a>> {
        KeywordCommand::new(PromptCommandKind::Tag, &TAG_ALIASES).recognize(query)
    }
}

/// Named [`PromptGrammar`] envelope (`R15`) encapsulating the composed
/// `ChainedGrammar<RenameCommand, TagCommand>` decorator chain active whenever a document target
/// is focused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContentCommands {
    inner: ChainedGrammar<RenameCommand, TagCommand>,
}

impl ContentCommands {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            inner: ChainedGrammar::new(RenameCommand::new(), TagCommand::new()),
        }
    }
}

impl Default for ContentCommands {
    fn default() -> Self {
        Self::new()
    }
}

impl PromptGrammar for ContentCommands {
    fn recognize<'a>(&self, query: &'a str) -> Option<CommandInvocation<'a>> {
        self.inner.recognize(query)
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
    fn recognizes_rename_and_tag_commands_only_after_separator_whitespace() {
        let commands = ContentCommands::new();
        let grammar: &dyn PromptGrammar = &commands;

        // Without trailing separator whitespace, partial or full words remain Plain text.
        assert_eq!(
            IntentPrompt::recognize("title", grammar),
            IntentPrompt::Plain("title")
        );
        assert_eq!(
            IntentPrompt::recognize("tag", grammar),
            IntentPrompt::Plain("tag")
        );
        assert_eq!(
            IntentPrompt::recognize("Einkaufsliste", grammar),
            IntentPrompt::Plain("Einkaufsliste")
        );

        // With trailing space, command snaps into CommandInvocation with empty argument.
        assert_eq!(
            IntentPrompt::recognize("title ", grammar),
            IntentPrompt::Command(CommandInvocation::new(
                PromptCommandKind::Rename,
                "title",
                ""
            ))
        );
        assert_eq!(
            IntentPrompt::recognize("titel Sommerurlaub ", grammar),
            IntentPrompt::Command(CommandInvocation::new(
                PromptCommandKind::Rename,
                "titel",
                "Sommerurlaub "
            ))
        );
        assert_eq!(
            IntentPrompt::recognize("Rename Project Alpha", grammar),
            IntentPrompt::Command(CommandInvocation::new(
                PromptCommandKind::Rename,
                "Rename",
                "Project Alpha"
            ))
        );
        assert_eq!(
            IntentPrompt::recognize("umbenennen Entwurf", grammar),
            IntentPrompt::Command(CommandInvocation::new(
                PromptCommandKind::Rename,
                "umbenennen",
                "Entwurf"
            ))
        );
        assert_eq!(
            IntentPrompt::recognize("tag arbeit", grammar),
            IntentPrompt::Command(CommandInvocation::new(
                PromptCommandKind::Tag,
                "tag",
                "arbeit"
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
