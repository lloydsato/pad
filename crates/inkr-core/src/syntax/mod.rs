//! Syntax highlighting, and everything that depends on knowing what is code
//! and what is a comment: bracket matching, folding, the symbol list.
//!
//! Languages are data, not Rust. Each one is a small TOML file (see
//! `docs/languages.md`), and people can drop their own next to the built-in
//! ones.

mod grammar;
mod highlighter;
mod language;
mod languages;
mod lexer;
mod registry;
mod structure;

pub use highlighter::{Highlighter, LexJob, LexResult};
pub use language::{CommentStyle, Folding, Language, LanguageError, LanguageFile};
pub use lexer::{LineInfo, Token};
pub use registry::Registry;
pub use structure::{BracketPair, Symbol, SymbolKind, symbols};

use serde::{Deserialize, Serialize};

use crate::handwritten::did_you_mean;

macro_rules! styles {
    ($($variant:ident = $name:literal => $fallback:ident),* $(,)?) => {
        /// What a piece of text is. Themes give each a colour; a theme that
        /// leaves one out gets its fallback's.
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(rename_all = "kebab-case")]
        #[repr(u8)]
        pub enum Style {
            #[default]
            Text,
            $($variant),*
        }

        impl Style {
            pub const ALL: &'static [Style] = &[Style::Text, $(Style::$variant),*];

            pub fn name(self) -> &'static str {
                match self {
                    Self::Text => "text",
                    $(Self::$variant => $name),*
                }
            }

            /// The more general style to use when a theme does not mention
            /// this one.
            pub fn fallback(self) -> Style {
                match self {
                    Self::Text => Self::Text,
                    $(Self::$variant => Self::$fallback),*
                }
            }
        }
    };
}

styles! {
    Comment = "comment" => Text,
    Doc = "doc" => Comment,
    Keyword = "keyword" => Text,
    Type = "type" => Text,
    Function = "function" => Text,
    Macro = "macro" => Function,
    Variable = "variable" => Text,
    Property = "property" => Text,
    Constant = "constant" => Number,
    Number = "number" => Text,
    String = "string" => Text,
    Escape = "escape" => Constant,
    Regex = "regex" => String,
    Operator = "operator" => Punctuation,
    Punctuation = "punctuation" => Text,
    Attribute = "attribute" => Preprocessor,
    Preprocessor = "preprocessor" => Keyword,
    Tag = "tag" => Keyword,
    Label = "label" => Constant,
    Heading = "heading" => Keyword,
    Strong = "strong" => Text,
    Emphasis = "emphasis" => Text,
    Strike = "strike" => Comment,
    Link = "link" => String,
    Code = "code" => String,
    Quote = "quote" => Comment,
    Marker = "marker" => Keyword,
    Inserted = "inserted" => String,
    Deleted = "deleted" => Comment,
    Error = "error" => Deleted,
    Warning = "warning" => Number,
    Info = "info" => Comment,
}

impl Style {
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|style| style.name() == name)
    }

    /// What to say about a name that no style has.
    pub(crate) fn unknown(name: &str) -> String {
        let guess = did_you_mean(name, Self::ALL.iter().map(|style| style.name()));
        format!("There is no kind of text called “{name}”{guess}")
    }

    /// Whether brackets in this text are structure rather than content.
    pub fn is_code(self) -> bool {
        !matches!(
            self,
            Self::Comment
                | Self::Doc
                | Self::String
                | Self::Escape
                | Self::Regex
                | Self::Heading
                | Self::Strong
                | Self::Emphasis
                | Self::Strike
                | Self::Link
                | Self::Code
                | Self::Quote
                | Self::Inserted
                | Self::Deleted
        )
    }
}
