//! Turning a language definition into something that can be run.
//!
//! A grammar is a set of states. Each state's rules are compiled into a single
//! automaton, so finding the next token costs one search however many rules
//! there are.

use std::sync::Arc;

use regex_automata::{meta, util::syntax};
use rustc_hash::FxHashMap;

use super::{
    Style,
    language::{Fault, LanguageFile, OneOrMany, RuleFile, StateFile, When, not_a_pattern},
};
use crate::handwritten::did_you_mean;

pub(super) struct Grammar {
    /// The first state is where a document starts.
    pub states: Vec<State>,
    pub words: FxHashMap<Box<str>, Style>,
    pub declares: FxHashMap<Box<str>, Style>,
    pub ignore_case: bool,
    pub calls: Option<Style>,
    pub capitalized: Option<Style>,
    pub uppercase: Option<Style>,
    pub members: Option<Style>,
    /// Patterns that end an embedded language.
    pub untils: Vec<Until>,
}

pub(super) struct State {
    pub style: Style,
    /// Indexed by [`After`]. Both are the same set when the state does not
    /// care what came before.
    pub rules: [Option<Arc<RuleSet>>; 2],
    pub end_literal: Option<String>,
    pub end_line: Option<String>,
    pub end_style: Style,
    pub line: bool,
    pub continued: Option<meta::Regex>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum After {
    Operator = 0,
    Value = 1,
}

pub(super) struct RuleSet {
    pub regex: meta::Regex,
    pub rules: Vec<Rule>,
}

#[derive(Clone)]
pub(super) struct Rule {
    pub style: Option<Style>,
    pub groups: Vec<Option<Style>>,
    pub words: bool,
    pub action: Action,
    pub remember: Option<usize>,
    pub stop_after: Option<usize>,
}

#[derive(Clone)]
pub(super) enum Action {
    Stay,
    Push(u16),
    Set(u16),
    Pop,
    Embed {
        language: Embedded,
        until: u16,
        pop: bool,
    },
}

#[derive(Clone)]
pub(super) enum Embedded {
    Named(Arc<str>),
    /// The text of this capture group names it.
    Group(usize),
}

pub(super) struct Until {
    pub regex: meta::Regex,
    pub style: Option<Style>,
    pub groups: Vec<Option<Style>>,
}

/// Shorthands for what every other rule would otherwise spell out. Patterns
/// work on bytes, and any byte above ASCII is part of a letter.
pub(super) fn expand(pattern: &str) -> String {
    pattern
        .replace("{id}", r"(?:[A-Za-z_\x80-\xff][0-9A-Za-z_\x80-\xff]*)")
        .replace("{w}", r"[0-9A-Za-z_\x80-\xff]")
}

/// One automaton for several patterns. Says which of them is wrong, and why.
fn regexes(patterns: &[String], ignore_case: bool) -> Result<meta::Regex, (usize, String)> {
    let expanded: Vec<String> = patterns.iter().map(|pattern| expand(pattern)).collect();
    meta::Regex::builder()
        .configure(
            meta::Regex::config()
                .utf8_empty(false)
                .nfa_size_limit(Some(20 << 20))
                .hybrid_cache_capacity(4 << 20),
        )
        .syntax(
            syntax::Config::new()
                .unicode(false)
                .utf8(false)
                .case_insensitive(ignore_case),
        )
        .build_many(&expanded)
        .map_err(|error| {
            let reason = std::error::Error::source(&error).map(ToString::to_string);
            let reason = reason.unwrap_or_else(|| error.to_string());
            let which = error.pattern().map_or(0, |pattern| pattern.as_usize());
            let pattern = patterns.get(which).map_or("", String::as_str);
            (which, not_a_pattern(pattern, &reason))
        })
}

/// The pattern that is called `place` in the file.
fn regex(place: &str, pattern: &str, ignore_case: bool) -> Result<meta::Regex, Fault> {
    let regex = regexes(&[pattern.to_owned()], ignore_case);
    regex.map_err(|(_, what)| Fault::new(&[place], what))
}

/// The look that is called `name`, where something called `place` asks for it.
fn style(place: &[&str], name: &str) -> Result<Style, Fault> {
    Style::parse(name).ok_or_else(|| Fault::new(place, Style::unknown(name)))
}

fn style_option(place: &str, name: &Option<String>) -> Result<Option<Style>, Fault> {
    let name = name.as_deref();
    name.map(|name| style(&[place], name)).transpose()
}

fn group_styles(place: &str, names: &[String]) -> Result<Vec<Option<Style>>, Fault> {
    names
        .iter()
        .map(|name| {
            if name.is_empty() {
                Ok(None)
            } else {
                style(&[place], name).map(Some)
            }
        })
        .collect()
}

impl Grammar {
    pub fn compile(file: &LanguageFile) -> Result<Self, Fault> {
        let ignore_case = file.ignore_case.unwrap_or(false);
        let fold = |word: &str| -> Box<str> {
            if ignore_case {
                word.to_lowercase().into()
            } else {
                word.into()
            }
        };

        let mut words = FxHashMap::default();
        for (name, list) in &file.words {
            let style = style(&["words", name], name)?;
            for word in list.split_whitespace() {
                words.entry(fold(word)).or_insert(style);
            }
        }
        let mut declares = FxHashMap::default();
        for (word, name) in &file.declares {
            declares.insert(fold(word), style(&["declares", word], name)?);
        }

        let mut builder = Builder {
            file,
            ignore_case,
            names: Vec::new(),
            sources: Vec::new(),
            untils: Vec::new(),
        };
        // The root has to be first, and working it out adds states of its own.
        builder.add("root", StateFile::default());
        builder.sources[0] = builder.root();
        for (name, state) in &file.states {
            builder.add(name, state.clone());
        }
        let states = (0..builder.sources.len())
            .map(|index| builder.state(index))
            .collect::<Result<Vec<_>, _>>()?;

        Ok(Self {
            states,
            words,
            declares,
            ignore_case,
            calls: style_option("calls", &file.calls)?,
            capitalized: style_option("capitalized", &file.capitalized)?,
            uppercase: style_option("uppercase", &file.uppercase)?,
            members: style_option("members", &file.members)?,
            untils: builder.untils,
        })
    }
}

struct Builder<'a> {
    file: &'a LanguageFile,
    ignore_case: bool,
    names: Vec<String>,
    sources: Vec<StateFile>,
    untils: Vec<Until>,
}

impl Builder<'_> {
    fn add(&mut self, name: &str, state: StateFile) {
        self.names.push(name.to_owned());
        self.sources.push(state);
    }

    /// The root state: the file's own rules, then what its summary fields
    /// (`line-comment`, `strings`, …) stand for.
    fn root(&mut self) -> StateFile {
        let mut rules = self.file.rules.clone();
        rules.extend(self.implied_rules());
        StateFile {
            rules,
            ..StateFile::default()
        }
    }

    fn implied_rules(&mut self) -> Vec<RuleFile> {
        let file = self.file;
        let mut rules = Vec::new();

        let line_comments = file
            .line_comment
            .clone()
            .map(OneOrMany::into_vec)
            .unwrap_or_default();
        for prefix in &line_comments {
            // A prefix that is a word, like REM, must not match inside one.
            let boundary = match prefix.chars().next_back() {
                Some(c) if c.is_alphanumeric() => r"\b",
                _ => "",
            };
            let before = match prefix.chars().next() {
                _ if file.spaced_comments.unwrap_or(false) => r"(?:^|\s)",
                Some(c) if c.is_alphanumeric() => r"\b",
                _ => "",
            };
            rules.push(RuleFile {
                pattern: format!("{before}{}{boundary}.*", regex_syntax_escape(prefix)),
                style: Some("comment".into()),
                ..RuleFile::default()
            });
        }

        if let Some([open, close]) = &file.block_comment {
            let mut inner = Vec::new();
            if file.nested_comments.unwrap_or(false) {
                inner.push(RuleFile {
                    pattern: regex_syntax_escape(open),
                    push: Some("block-comment".into()),
                    ..RuleFile::default()
                });
            }
            self.add(
                "block-comment",
                StateFile {
                    style: Some("comment".into()),
                    end: Some(regex_syntax_escape(close)),
                    rules: inner,
                    ..StateFile::default()
                },
            );
            rules.push(RuleFile {
                pattern: regex_syntax_escape(open),
                push: Some("block-comment".into()),
                ..RuleFile::default()
            });
        }

        let escape = file.string_escape.as_deref().unwrap_or("backslash");
        let multiline = file.multiline_strings.clone().unwrap_or_default();
        let single = file
            .strings
            .clone()
            .unwrap_or_else(|| vec!["\"".into(), "'".into()]);
        // Longer quotes first, so """ is not taken for "" and ".
        let mut quotes: Vec<(String, bool)> = multiline
            .into_iter()
            .map(|quote| (quote, true))
            .chain(single.into_iter().map(|quote| (quote, false)))
            .collect();
        quotes.sort_by_key(|(quote, _)| std::cmp::Reverse(quote.len()));
        for (quote, multiline) in quotes {
            let name = format!("string {quote}");
            let end = regex_syntax_escape(&quote);
            let mut inner = Vec::new();
            match escape {
                "backslash" => inner.push(RuleFile {
                    pattern: ESCAPE.into(),
                    style: Some("escape".into()),
                    ..RuleFile::default()
                }),
                "double" => inner.push(RuleFile {
                    pattern: format!("{end}{end}"),
                    style: Some("escape".into()),
                    ..RuleFile::default()
                }),
                _ => {}
            }
            // A language may say what else goes on inside its strings, in all
            // of them or only between certain quotes.
            let include = [format!("in-string {quote}"), "in-string".to_owned()]
                .into_iter()
                .filter(|name| file.states.contains_key(name))
                .collect();
            self.add(
                &name,
                StateFile {
                    style: Some("string".into()),
                    end: Some(end.clone()),
                    line: !multiline,
                    continued: (escape == "backslash").then(|| r"\\$".to_owned()),
                    rules: inner,
                    include,
                    ..StateFile::default()
                },
            );
            rules.push(RuleFile {
                pattern: end,
                push: Some(name),
                ..RuleFile::default()
            });
        }

        if file.standard_rules.unwrap_or(true) {
            let extra: String = file
                .word_chars
                .iter()
                .flat_map(|chars| chars.chars())
                .flat_map(|c| ['\\', c])
                .collect();
            rules.extend([
                RuleFile {
                    pattern: NUMBER.into(),
                    style: Some("number".into()),
                    ..RuleFile::default()
                },
                RuleFile {
                    pattern: format!(r"[A-Za-z_\x80-\xff{extra}][0-9A-Za-z_\x80-\xff{extra}]*"),
                    words: true,
                    ..RuleFile::default()
                },
                RuleFile {
                    pattern: r"\.\.+".into(),
                    style: Some("operator".into()),
                    ..RuleFile::default()
                },
                RuleFile {
                    pattern: r"[-+*/%=<>!&|^~?:@]+".into(),
                    style: Some("operator".into()),
                    ..RuleFile::default()
                },
                RuleFile {
                    pattern: r"[()\[\]{};,.]".into(),
                    style: Some("punctuation".into()),
                    ..RuleFile::default()
                },
            ]);
        }
        rules
    }

    /// Which state is called `name`, where something called `place` asks for it.
    fn index_of(&self, place: &str, name: &str) -> Result<u16, Fault> {
        self.names
            .iter()
            .position(|known| known == name)
            .map(|index| index as u16)
            .ok_or_else(|| {
                let guess = did_you_mean(name, self.file.states.keys().map(String::as_str));
                let what = format!("There is no state called “{name}”{guess}");
                Fault::new(&[place], what)
            })
    }

    fn state(&mut self, index: usize) -> Result<State, Fault> {
        let source = self.sources[index].clone();
        let within = |fault: Fault| fault.within(&source.place);
        let own_style = style_option("style", &source.style).map_err(within)?;
        let own_style = own_style.unwrap_or_default();
        let end_style = style_option("end-style", &source.end_style).map_err(within)?;
        let end_style = end_style.unwrap_or(own_style);
        let continued = source.continued.as_deref();
        let continued = continued.map(|pattern| regex("continued", pattern, self.ignore_case));
        let continued = continued.transpose().map_err(within)?;

        let mut rules = self.file.everywhere.clone();
        if let Some(end) = &source.end {
            regex("end", end, self.ignore_case).map_err(within)?;
            rules.push(RuleFile {
                pattern: end.clone(),
                style: Some(end_style.name().into()),
                pop: true,
                ..RuleFile::default()
            });
        }
        rules.extend(source.rules.iter().cloned());
        let mut included = vec![index];
        self.include(&source, &mut included, &mut rules)?;

        // Escapes have to win over the end of a string, and both start at
        // different characters, so the order above only matters for doubled
        // quotes: `""` inside a string is not its end.
        if let Some(end) = &source.end {
            let doubled = format!("{end}{end}");
            if let Some(at) = rules.iter().position(|rule| rule.pattern == doubled) {
                let rule = rules.remove(at);
                rules.insert(0, rule);
            }
        }

        let sensitive = rules.iter().any(|rule| rule.when.is_some());
        let at_operator = self.rule_set(&rules, After::Operator)?;
        let after_value = if sensitive {
            self.rule_set(&rules, After::Value)?
        } else {
            at_operator.clone()
        };
        Ok(State {
            style: own_style,
            rules: [at_operator, after_value],
            end_literal: source.end_literal,
            end_line: source.end_line,
            end_style,
            line: source.line,
            continued,
        })
    }

    /// Adds the rules of the states that `state` includes.
    fn include(
        &self,
        state: &StateFile,
        included: &mut Vec<usize>,
        rules: &mut Vec<RuleFile>,
    ) -> Result<(), Fault> {
        for name in &state.include {
            let index = self.index_of("include", name);
            let index = index.map_err(|fault| fault.within(&state.place))? as usize;
            if included.contains(&index) {
                continue;
            }
            included.push(index);
            let source = &self.sources[index];
            rules.extend(source.rules.iter().cloned());
            self.include(source, included, rules)?;
        }
        Ok(())
    }

    fn rule_set(
        &mut self,
        rules: &[RuleFile],
        after: After,
    ) -> Result<Option<Arc<RuleSet>>, Fault> {
        let applicable: Vec<&RuleFile> = rules
            .iter()
            .filter(|rule| match rule.when {
                None => true,
                Some(When::ValueStart) => after == After::Operator,
                Some(When::AfterValue) => after == After::Value,
            })
            .collect();
        if applicable.is_empty() {
            return Ok(None);
        }
        let patterns: Vec<String> = applicable.iter().map(|rule| rule.pattern.clone()).collect();
        let compiled = applicable
            .iter()
            .map(|rule| self.rule(rule).map_err(|fault| fault.within(&rule.place)))
            .collect::<Result<Vec<_>, _>>()?;
        let regex = regexes(&patterns, self.ignore_case)
            .map_err(|(nth, what)| Fault::new(&["match"], what).within(&applicable[nth].place))?;
        Ok(Some(Arc::new(RuleSet {
            regex,
            rules: compiled,
        })))
    }

    fn rule(&mut self, rule: &RuleFile) -> Result<Rule, Fault> {
        if rule.pattern.is_empty() {
            return Err(Fault::new(&[], "This rule has no “match”".to_owned()));
        }
        let action = if let Some(target) = &rule.push {
            Action::Push(self.index_of("push", target)?)
        } else if let Some(target) = &rule.set {
            Action::Set(self.index_of("set", target)?)
        } else if rule.embed.is_some() || rule.embed_group.is_some() {
            let until = rule.until.as_deref().ok_or_else(|| {
                let what = "“embed” needs an “until” for where it ends";
                Fault::new(&["embed"], what.to_owned())
            })?;
            self.untils.push(Until {
                regex: regex("until", until, self.ignore_case)?,
                style: style_option("until-style", &rule.until_style)?,
                groups: group_styles("until-styles", &rule.until_styles)?,
            });
            Action::Embed {
                language: match (&rule.embed, rule.embed_group) {
                    (Some(name), _) => Embedded::Named(name.as_str().into()),
                    (None, Some(group)) => Embedded::Group(group),
                    (None, None) => unreachable!("checked above"),
                },
                until: (self.untils.len() - 1) as u16,
                pop: rule.pop,
            }
        } else if rule.pop {
            Action::Pop
        } else {
            Action::Stay
        };

        // An opening quote looks like the string it opens unless told
        // otherwise.
        let mut own_style = style_option("style", &rule.style)?;
        if own_style.is_none()
            && rule.styles.is_empty()
            && let Some(target) = &rule.push
        {
            let target = self.index_of("push", target)? as usize;
            let state = &self.sources[target];
            let style = style_option("style", &state.style);
            own_style = style.map_err(|fault| fault.within(&state.place))?;
        }
        Ok(Rule {
            style: own_style,
            groups: group_styles("styles", &rule.styles)?,
            words: rule.words,
            action,
            remember: rule.remember,
            stop_after: rule.stop_after,
        })
    }
}

const ESCAPE: &str =
    r"\\(?:x[0-9A-Fa-f]{2}|u\{[0-9A-Fa-f_]*\}|u[0-9A-Fa-f]{4}|U[0-9A-Fa-f]{8}|[0-7]{1,3}|.)";

const NUMBER: &str = r"\b(?:0[xX][0-9A-Fa-f_]+|0[bB][01_]+|0[oO][0-7_]+|[0-9][0-9_]*(?:\.[0-9][0-9_]*)?(?:[eE][-+]?[0-9][0-9_]*)?)[0-9A-Za-z_]*";

fn regex_syntax_escape(literal: &str) -> String {
    regex::escape(literal)
}
