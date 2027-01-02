//! Language definition files and what editing commands need to know about a
//! language.

use std::{
    collections::BTreeMap,
    fmt,
    sync::{Arc, OnceLock},
};

use regex::bytes::Regex;
use serde::Deserialize;

use super::{SymbolKind, grammar::Grammar};
use crate::{
    chars::WordChars,
    handwritten::{self, Mistake, did_you_mean, line_of, pattern_problem},
};

/// A language definition as written in TOML.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default, rename_all = "kebab-case")]
pub struct LanguageFile {
    pub name: String,
    /// Start from another definition and change only what differs.
    pub extends: Option<String>,
    pub extensions: Vec<String>,
    /// Whole file names, for files that have no useful extension.
    pub filenames: Vec<String>,
    /// Other names, as used after ``` in Markdown.
    pub aliases: Vec<String>,
    /// Recognises the language from a file's first line.
    pub first_line: Option<String>,
    /// Left out of menus; exists to be embedded or extended.
    pub hidden: bool,

    pub line_comment: Option<OneOrMany>,
    /// A comment has to come first on its line or after a space, so that
    /// `a#b` is not one.
    pub spaced_comments: Option<bool>,
    pub block_comment: Option<[String; 2]>,
    pub nested_comments: Option<bool>,
    /// Quotes that open a string ending on the same line.
    pub strings: Option<Vec<String>>,
    /// Quotes that open a string that may run over several lines.
    pub multiline_strings: Option<Vec<String>>,
    /// How a quote is written inside a string: `backslash`, `double` or `none`.
    pub string_escape: Option<String>,
    /// Whether to add the usual rules for numbers, names and operators.
    pub standard_rules: Option<bool>,
    pub ignore_case: Option<bool>,
    /// Characters besides letters, digits and `_` that belong to names.
    pub word_chars: Option<String>,
    /// Style for names followed by `(`.
    pub calls: Option<String>,
    /// Style for names that start with a capital.
    pub capitalized: Option<String>,
    /// Style for NAMES_IN_CAPITALS.
    pub uppercase: Option<String>,
    /// Style for names after a dot.
    pub members: Option<String>,

    /// Words by style: `keyword = "if else for"`.
    pub words: BTreeMap<String, String>,
    /// What the name after a keyword is: `fn = "function"`.
    pub declares: BTreeMap<String, String>,
    pub rules: Vec<RuleFile>,
    /// Rules that come first in every state: `<?php` interrupts anything.
    pub everywhere: Vec<RuleFile>,
    pub states: BTreeMap<String, StateFile>,

    pub auto_close: Option<Vec<String>>,
    /// A line matching this makes the next one indent further.
    pub indent_after: Option<String>,
    /// A line matching this moves back one level as it is typed.
    pub outdent: Option<String>,
    pub folding: Option<Folding>,
    pub tab_size: Option<usize>,
    pub insert_tabs: Option<bool>,
    pub symbols: Vec<SymbolFile>,
    /// List the symbols of embedded languages too: the functions in a page's
    /// scripts are worth jumping to, the ones in a manual's examples are not.
    pub embedded_symbols: Option<bool>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(untagged, expecting = "expected text in quotes, or a list of it")]
pub enum OneOrMany {
    One(String),
    Many(Vec<String>),
}

impl OneOrMany {
    pub fn into_vec(self) -> Vec<String> {
        match self {
            Self::One(one) => vec![one],
            Self::Many(many) => many,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default, rename_all = "kebab-case")]
pub struct RuleFile {
    /// Where it is in its file, see [`line_of`].
    #[serde(skip)]
    pub place: Vec<String>,
    #[serde(rename = "match")]
    pub pattern: String,
    pub style: Option<String>,
    /// Styles for capture groups, in order.
    pub styles: Vec<String>,
    /// Look the match up in the word lists.
    pub words: bool,
    /// Take only what this group ends with. Anything the pattern matched after
    /// it was there to look ahead, and is left for the next rule.
    pub stop_after: Option<usize>,
    pub push: Option<String>,
    pub set: Option<String>,
    pub pop: bool,
    /// Hand over to another language until `until` matches. With `pop`, what
    /// follows is back in the state below this one.
    pub embed: Option<String>,
    /// Like `embed`, but the language is named by this capture group.
    pub embed_group: Option<usize>,
    pub until: Option<String>,
    pub until_style: Option<String>,
    /// Styles for the capture groups of `until`, in order.
    pub until_styles: Vec<String>,
    /// Keep the text of this capture group for the pushed state's `end`.
    pub remember: Option<usize>,
    /// Only where a value may start, or only right after one. This is how `/`
    /// is told apart as a regular expression or a division.
    pub when: Option<When>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum When {
    ValueStart,
    AfterValue,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default, rename_all = "kebab-case")]
pub struct StateFile {
    /// Where it is in its file, see [`line_of`].
    #[serde(skip)]
    pub place: Vec<String>,
    /// Style of text no rule matches.
    pub style: Option<String>,
    /// A pattern that ends the state.
    pub end: Option<String>,
    pub end_style: Option<String>,
    /// Literal text that ends the state; `{}` is what the opening rule
    /// remembered.
    pub end_literal: Option<String>,
    /// Like `end_literal`, but it has to be alone on its line.
    pub end_line: Option<String>,
    /// The state cannot outlive its line.
    pub line: bool,
    /// Unless the line matches this.
    pub continued: Option<String>,
    pub rules: Vec<RuleFile>,
    /// Use the rules of other states after this one's own.
    pub include: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct SymbolFile {
    pub kind: String,
    #[serde(rename = "match")]
    pub pattern: String,
    /// Nest by the length of this group, such as the `#`s of a heading.
    #[serde(default)]
    pub level_group: Option<usize>,
}

/// How a language's code folds.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Folding {
    /// Between brackets that open and close on different lines.
    Brackets,
    /// Lines indented further than the one above them.
    #[default]
    Indent,
    /// Sections under headings.
    Headings,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommentStyle {
    pub line: Option<String>,
    pub block: Option<(String, String)>,
}

/// A language, ready to use. The grammar is compiled the first time it is
/// needed.
pub struct Language {
    pub id: String,
    pub name: String,
    pub comments: CommentStyle,
    pub word_chars: WordChars,
    pub ignore_case: bool,
    /// Pairs inserted together while typing.
    pub auto_close: Vec<(char, char)>,
    pub indent_after: Option<Regex>,
    pub outdent: Option<Regex>,
    pub folding: Folding,
    pub tab_size: Option<usize>,
    pub insert_tabs: Option<bool>,
    /// Every word in the definition, for completion.
    pub vocabulary: Vec<String>,
    pub(super) symbols: Vec<SymbolRule>,
    pub(super) embedded_symbols: bool,
    pub(super) grammar: Grammar,
}

pub(super) struct SymbolRule {
    pub kind: super::SymbolKind,
    pub pattern: Regex,
    pub level_group: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct LanguageError {
    pub language: String,
    pub mistake: Mistake,
}

impl fmt::Display for LanguageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.language, self.mistake)
    }
}

impl std::error::Error for LanguageError {}

/// What is wrong in a definition.
#[derive(Debug)]
pub(super) struct Fault {
    /// What it is in, see [`line_of`].
    place: Vec<String>,
    what: String,
}

impl Fault {
    pub fn new(place: &[&str], what: String) -> Self {
        Self {
            place: place.iter().map(|&name| name.to_owned()).collect(),
            what,
        }
    }

    /// The same, if its place is one within another.
    pub fn within(mut self, outer: &[String]) -> Self {
        self.place.splice(0..0, outer.iter().cloned());
        self
    }

    pub fn in_file(self, source: &str) -> Mistake {
        Mistake {
            line: line_of(source, &self.place),
            what: self.what,
        }
    }
}

impl LanguageFile {
    pub fn parse(id: &str, source: &str) -> Result<Self, LanguageError> {
        let mut file: Self = handwritten::read(source).map_err(|mistake| LanguageError {
            language: id.to_owned(),
            mistake,
        })?;
        if file.name.is_empty() {
            file.name = id.to_owned();
        }
        let place = |path: &[&str]| path.iter().map(|&name| name.to_owned()).collect();
        for (nth, rule) in file.rules.iter_mut().enumerate() {
            rule.place = place(&["rules", &nth.to_string()]);
        }
        for (name, state) in &mut file.states {
            state.place = place(&["states", name]);
            for (nth, rule) in state.rules.iter_mut().enumerate() {
                rule.place = place(&["states", name, "rules", &nth.to_string()]);
            }
        }
        for (nth, rule) in file.everywhere.iter_mut().enumerate() {
            rule.place = place(&["everywhere", &nth.to_string()]);
        }
        Ok(file)
    }

    /// Lays this definition over the one it extends.
    pub fn over(mut self, base: Self) -> Self {
        macro_rules! inherit {
            ($($field:ident),*) => {
                $(if self.$field.is_none() {
                    self.$field = base.$field;
                })*
            };
        }
        inherit!(
            line_comment,
            spaced_comments,
            block_comment,
            nested_comments,
            strings,
            multiline_strings,
            string_escape,
            standard_rules,
            ignore_case,
            word_chars,
            calls,
            capitalized,
            uppercase,
            members,
            auto_close,
            indent_after,
            outdent,
            folding,
            tab_size,
            insert_tabs,
            embedded_symbols
        );
        // Words add up: a dialect usually has the same keywords and then some.
        for (style, words) in base.words {
            let own = self.words.entry(style).or_default();
            own.push(' ');
            own.push_str(&words);
        }
        for (word, style) in base.declares {
            self.declares.entry(word).or_insert(style);
        }
        for (name, state) in base.states {
            self.states.entry(name).or_insert(state);
        }
        self.rules.extend(base.rules);
        self.everywhere.extend(base.everywhere);
        self.symbols.extend(base.symbols);
        self.extends = None;
        self
    }
}

impl Language {
    pub(super) fn compile(id: &str, file: LanguageFile) -> Result<Self, Fault> {
        let regex = |pattern: &str, place: &[&str]| {
            regex::bytes::RegexBuilder::new(&super::grammar::expand(pattern))
                .unicode(false)
                .case_insensitive(file.ignore_case.unwrap_or(false))
                .build()
                .map_err(|error| Fault::new(place, not_a_pattern(pattern, &error.to_string())))
        };
        let regex_of = |name: &str, pattern: &Option<String>| {
            let pattern = pattern.as_deref();
            pattern.map(|pattern| regex(pattern, &[name])).transpose()
        };

        if let Some(pattern) = &file.first_line
            && let Err(error) = Regex::new(pattern)
        {
            let what = not_a_pattern(pattern, &error.to_string());
            return Err(Fault::new(&["first-line"], what));
        }

        let mut auto_close = Vec::new();
        let default_pairs = ["()", "[]", "{}", "\"\"", "''", "``"].map(String::from);
        for pair in file.auto_close.as_deref().unwrap_or(&default_pairs) {
            let mut chars = pair.chars();
            match (chars.next(), chars.next(), chars.next()) {
                (Some(open), Some(close), None) => auto_close.push((open, close)),
                _ => {
                    let what =
                        format!("“auto-close” takes pairs like “()”, and “{pair}” is not one");
                    return Err(Fault::new(&["auto-close"], what));
                }
            }
        }

        let symbols = file
            .symbols
            .iter()
            .enumerate()
            .map(|(nth, symbol)| {
                let nth = nth.to_string();
                let kind = SymbolKind::parse(&symbol.kind).ok_or_else(|| {
                    let names = SymbolKind::ALL.iter().map(|kind| kind.name());
                    let guess = did_you_mean(&symbol.kind, names);
                    let what =
                        format!("There is no kind of symbol called “{}”{guess}", symbol.kind);
                    Fault::new(&["symbols", &nth, "kind"], what)
                })?;
                let place = ["symbols", &nth, "match"];
                let pattern = regex(&symbol.pattern, &place)?;
                if !pattern.capture_names().flatten().any(|name| name == "name") {
                    let what = "The pattern of a symbol needs a group called “name”";
                    return Err(Fault::new(&place, what.to_owned()));
                }
                Ok(SymbolRule {
                    kind,
                    pattern,
                    level_group: symbol.level_group,
                })
            })
            .collect::<Result<_, _>>()?;

        let mut vocabulary: Vec<String> = file
            .words
            .values()
            .flat_map(|words| words.split_whitespace())
            .filter(|word| word.len() > 2)
            .map(str::to_owned)
            .collect();
        vocabulary.sort_unstable();
        vocabulary.dedup();

        let line_comments = file
            .line_comment
            .clone()
            .map(OneOrMany::into_vec)
            .unwrap_or_default();
        Ok(Self {
            id: id.to_owned(),
            name: file.name.clone(),
            comments: CommentStyle {
                line: line_comments.first().cloned(),
                block: file
                    .block_comment
                    .clone()
                    .map(|[open, close]| (open, close)),
            },
            word_chars: WordChars::new(file.word_chars.clone().unwrap_or_default()),
            ignore_case: file.ignore_case.unwrap_or(false),
            auto_close,
            indent_after: regex_of("indent-after", &file.indent_after)?,
            outdent: regex_of("outdent", &file.outdent)?,
            folding: file.folding.unwrap_or_default(),
            tab_size: file.tab_size.map(|size| size.clamp(1, 32)),
            insert_tabs: file.insert_tabs,
            vocabulary,
            symbols,
            embedded_symbols: file.embedded_symbols.unwrap_or(false),
            grammar: Grammar::compile(&file)?,
        })
    }

    /// Text with no structure at all.
    pub fn plain() -> Arc<Self> {
        static PLAIN: OnceLock<Arc<Language>> = OnceLock::new();
        PLAIN
            .get_or_init(|| {
                let file = LanguageFile {
                    name: "Plain Text".into(),
                    standard_rules: Some(false),
                    auto_close: Some(vec![]),
                    ..LanguageFile::default()
                };
                Arc::new(Self::compile("text", file).expect("an empty grammar always compiles"))
            })
            .clone()
    }

    pub fn is_plain(&self) -> bool {
        self.id == "text"
    }
}

/// What is wrong with a pattern in a language file.
pub(super) fn not_a_pattern(pattern: &str, error: &str) -> String {
    format!(
        "The pattern “{pattern}” is not right. {}",
        pattern_problem(error)
    )
}

impl fmt::Debug for Language {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Language({})", self.id)
    }
}
