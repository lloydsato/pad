//! Running a grammar over one line at a time.
//!
//! What carries over from one line to the next is a stack of states: inside a
//! comment, inside a string inside a template inside a tag. Stacks are interned
//! so that each is a single number, which is what makes it cheap to remember
//! one for every line and to notice when an edit stops mattering.

use std::sync::Arc;

use regex_automata::{Anchored, Input, util::captures::Captures};
use rustc_hash::FxHashMap;

use super::{
    Style,
    grammar::{Action, After, Embedded, Grammar, RuleSet, State, Until},
    language::Language,
    registry::Registry,
};

/// A styled stretch of a line, in bytes from its start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token {
    pub start: u32,
    pub end: u32,
    pub style: Style,
}

/// A stack of states.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct StateId(u32);

impl StateId {
    pub(super) fn index(self) -> usize {
        self.0 as usize
    }
}

/// What the highlighter remembers about a line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LineInfo {
    /// The state the line starts in.
    pub state: StateId,
    /// Brackets closed on this line that were opened before it.
    pub closes: u16,
    /// Brackets opened on this line and still open at its end.
    pub opens: u16,
}

/// Beyond this a line is not worth colouring: it is data, and lexing all of it
/// again on every keystroke would be felt.
pub(super) const LINE_LIMIT: usize = 20_000;

/// Deeper nesting than this is a runaway, not a document.
const DEPTH_LIMIT: u16 = 120;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Node {
    parent: Option<StateId>,
    depth: u16,
    language: u16,
    state: u16,
    remembered: Option<Arc<str>>,
    /// Set on the bottom state of an embedded language: whose `until` ends it.
    until: Option<(u16, u16)>,
    /// The nearest state below, or this one, that has an `until`.
    embed: Option<StateId>,
}

#[derive(Clone)]
pub(super) struct StateTable {
    nodes: Vec<Node>,
    index: FxHashMap<Node, StateId>,
    languages: Vec<Arc<Language>>,
}

impl StateTable {
    pub fn new(language: Arc<Language>) -> Self {
        let mut table = Self {
            nodes: Vec::new(),
            index: FxHashMap::default(),
            languages: vec![language],
        };
        table.intern(Node {
            parent: None,
            depth: 0,
            language: 0,
            state: 0,
            remembered: None,
            until: None,
            embed: None,
        });
        table
    }

    fn intern(&mut self, node: Node) -> StateId {
        if let Some(&id) = self.index.get(&node) {
            return id;
        }
        let id = StateId(self.nodes.len() as u32);
        self.nodes.push(node.clone());
        self.index.insert(node, id);
        id
    }

    fn node(&self, id: StateId) -> &Node {
        &self.nodes[id.0 as usize]
    }

    fn language_index(&mut self, language: &Arc<Language>) -> u16 {
        let known = self
            .languages
            .iter()
            .position(|known| Arc::ptr_eq(known, language));
        known.unwrap_or_else(|| {
            self.languages.push(language.clone());
            self.languages.len() - 1
        }) as u16
    }

    fn push(&mut self, parent: StateId, state: u16, remembered: Option<Arc<str>>) -> StateId {
        let below = self.node(parent);
        if below.depth >= DEPTH_LIMIT {
            return parent;
        }
        let node = Node {
            parent: Some(parent),
            depth: below.depth + 1,
            language: below.language,
            state,
            remembered,
            until: None,
            embed: below.embed,
        };
        self.intern(node)
    }

    fn push_language(
        &mut self,
        parent: StateId,
        language: &Arc<Language>,
        until: (u16, u16),
    ) -> StateId {
        let below = self.node(parent);
        if below.depth >= DEPTH_LIMIT {
            return parent;
        }
        let depth = below.depth + 1;
        let language = self.language_index(language);
        let mut node = Node {
            parent: Some(parent),
            depth,
            language,
            state: 0,
            remembered: None,
            until: Some(until),
            embed: None,
        };
        // The state refers to itself, so find out where it is going to live.
        node.embed = Some(StateId(self.nodes.len() as u32));
        if let Some(known) = self.find_embed(&node) {
            return known;
        }
        self.intern(node)
    }

    fn find_embed(&self, wanted: &Node) -> Option<StateId> {
        self.nodes
            .iter()
            .enumerate()
            .find(|(index, node)| {
                node.embed == Some(StateId(*index as u32))
                    && node.parent == wanted.parent
                    && node.language == wanted.language
                    && node.until == wanted.until
            })
            .map(|(index, _)| StateId(index as u32))
    }

    fn pop(&self, id: StateId) -> StateId {
        let node = self.node(id);
        // An embedded language cannot close itself; only its `until` can.
        if node.until.is_some() {
            return id;
        }
        node.parent.unwrap_or(id)
    }

    /// The language in effect, for commands like commenting that should suit
    /// the script inside a web page rather than the page.
    pub fn language(&self, id: StateId) -> &Arc<Language> {
        &self.languages[self.node(id).language as usize]
    }

    /// What text in this state looks like when no rule says otherwise.
    pub fn style(&self, id: StateId) -> Style {
        let node = self.node(id);
        self.language(id).grammar.states[node.state as usize].style
    }

    /// Takes over states worked out by a copy of this table, returning what
    /// each of its ids is called here.
    pub fn absorb(&mut self, other: &StateTable) -> Vec<StateId> {
        let mut renamed = Vec::with_capacity(other.nodes.len());
        for (index, node) in other.nodes.iter().enumerate() {
            let parent = node.parent.map(|parent| renamed[parent.0 as usize]);
            let id = match (parent, node.until) {
                (Some(parent), Some((owner, until))) => {
                    let owner = self.language_index(&other.languages[owner as usize]);
                    let language = other.languages[node.language as usize].clone();
                    self.push_language(parent, &language, (owner, until))
                }
                (Some(parent), None) => self.push(parent, node.state, node.remembered.clone()),
                (None, _) => StateId(index as u32),
            };
            renamed.push(id);
        }
        renamed
    }
}

/// Lexes lines. Holds scratch space, so keep one around.
#[derive(Default)]
pub(super) struct Lexer {
    captures: FxHashMap<usize, Captures>,
}

struct Cursor<'a> {
    line: &'a str,
    position: usize,
    state: StateId,
    after: After,
    /// Styles the next name, after a keyword like `fn` or `class`.
    declares: Option<Style>,
    after_dot: bool,
    tokens: &'a mut Vec<Token>,
}

impl Cursor<'_> {
    fn emit(&mut self, start: usize, end: usize, style: Style) {
        if style == Style::Text || start >= end {
            return;
        }
        // Patterns see bytes, so a match may end inside a character.
        let start = self.line.ceil_char_boundary(start) as u32;
        let end = self.line.ceil_char_boundary(end) as u32;
        if let Some(last) = self.tokens.last_mut()
            && last.style == style
            && last.end == start
        {
            last.end = end;
            return;
        }
        self.tokens.push(Token { start, end, style });
    }

    /// Notes what the last token means for the next one.
    fn note(&mut self, start: usize, end: usize, style: Style, is_word: bool) {
        let bytes = self.line.as_bytes();
        let text = bytes[start..end].trim_ascii_end();
        let Some(&last) = text.last() else {
            return;
        };
        if matches!(style, Style::Comment | Style::Doc) {
            return;
        }
        if !is_word {
            self.declares = None;
        }
        self.after = match last {
            b')' | b']' | b'}' => After::Value,
            _ if matches!(
                style,
                Style::Keyword | Style::Operator | Style::Punctuation | Style::Preprocessor
            ) =>
            {
                After::Operator
            }
            b'(' | b'[' | b'{' | b',' | b';' | b'=' | b':' => After::Operator,
            _ => After::Value,
        };
        // `a->b` reaches into `a`; `f() -> b` says what `f` returns.
        self.after_dot = match text {
            // With a space after it, it is PHP or Perl joining two strings.
            b"." => bytes
                .get(start + text.len())
                .is_some_and(|next| !next.is_ascii_whitespace()),
            b"->" => start > 0 && !bytes[start - 1].is_ascii_whitespace(),
            _ => false,
        };
    }
}

impl Lexer {
    /// Lexes one line, without its line ending, and returns the state the next
    /// line starts in.
    pub fn line(
        &mut self,
        table: &mut StateTable,
        registry: &Registry,
        line: &str,
        state: StateId,
        tokens: &mut Vec<Token>,
    ) -> StateId {
        tokens.clear();
        let line = &line[..line.floor_char_boundary(LINE_LIMIT)];
        let mut cursor = Cursor {
            line,
            position: 0,
            state: self.start_of_line(table, line, state, tokens),
            after: After::Operator,
            declares: None,
            after_dot: false,
            tokens,
        };
        if cursor.state != state {
            // The whole line was the end of a heredoc.
            return cursor.state;
        }

        loop {
            let end = self.end_of_embedding(table, &cursor);
            let limit = end.as_ref().map_or(line.len(), |end| end.start);
            if !self.region(table, registry, &mut cursor, limit) {
                // Another language just started, so its end has to be found.
                continue;
            }
            let Some(end) = end else {
                break;
            };
            self.leave_embedding(table, &mut cursor, end);
        }

        // Strings and the like that cannot run past the end of their line.
        let mut state = cursor.state;
        loop {
            let node = table.node(state);
            let current =
                &table.languages[node.language as usize].grammar.states[node.state as usize];
            let ends = current.line
                && !current
                    .continued
                    .as_ref()
                    .is_some_and(|pattern| pattern.is_match(line));
            let below = table.pop(state);
            if !ends || below == state {
                return state;
            }
            state = below;
        }
    }

    fn start_of_line(
        &mut self,
        table: &StateTable,
        line: &str,
        state: StateId,
        tokens: &mut Vec<Token>,
    ) -> StateId {
        let node = table.node(state);
        let current = &table.languages[node.language as usize].grammar.states[node.state as usize];
        let Some(template) = &current.end_line else {
            return state;
        };
        let wanted = fill(template, node.remembered.as_deref());
        let trimmed = line.trim();
        let trimmed = trimmed.trim_end_matches([';', ',', ')']);
        if trimmed != wanted {
            return state;
        }
        let start = line.len() - line.trim_start().len();
        tokens.push(Token {
            start: start as u32,
            end: (start + trimmed.len()) as u32,
            style: current.end_style,
        });
        table.pop(state)
    }

    /// Looks for where an embedded language stops. Outer languages come first:
    /// the end of a code block ends whatever was going on inside it.
    fn end_of_embedding(&self, table: &StateTable, cursor: &Cursor) -> Option<EmbedEnd> {
        let mut embed = table.node(cursor.state).embed;
        let mut found: Option<EmbedEnd> = None;
        while let Some(id) = embed {
            let node = table.node(id);
            let (owner, until) = node.until?;
            let pattern = &table.languages[owner as usize].grammar.untils[until as usize];
            let limit = found.as_ref().map_or(cursor.line.len(), |end| end.start);
            let input = Input::new(cursor.line).range(cursor.position..cursor.line.len());
            if let Some(hit) = pattern.regex.search(&input)
                && hit.start() <= limit
            {
                found = Some(EmbedEnd {
                    start: hit.start(),
                    end: hit.end(),
                    state: id,
                    owner,
                    until,
                });
            }
            embed = node.parent.and_then(|parent| table.node(parent).embed);
        }
        found
    }

    fn leave_embedding(&mut self, table: &StateTable, cursor: &mut Cursor, end: EmbedEnd) {
        let language = &table.languages[end.owner as usize];
        let until: &Until = &language.grammar.untils[end.until as usize];
        if until.groups.is_empty() {
            cursor.emit(end.start, end.end, until.style.unwrap_or_default());
        } else {
            let mut captures = until.regex.create_captures();
            let input = Input::new(cursor.line).range(end.start..end.end);
            until.regex.search_captures(&input, &mut captures);
            emit_groups(
                cursor,
                &captures,
                &until.groups,
                until.style.unwrap_or_default(),
                end.start,
                end.end,
            );
        }
        cursor.position = end.end;
        cursor.state = table.node(end.state).parent.unwrap_or(cursor.state);
        cursor.after = After::Operator;
        cursor.declares = None;
        cursor.after_dot = false;
    }

    /// Lexes up to `limit`. Returns false if it stopped short because another
    /// language started.
    fn region(
        &mut self,
        table: &mut StateTable,
        registry: &Registry,
        cursor: &mut Cursor,
        limit: usize,
    ) -> bool {
        let line = cursor.line;
        let bytes = &line.as_bytes()[..limit];
        let embed = table.node(cursor.state).embed;
        // Every step either moves forward or changes state, and a state that
        // keeps changing without moving has to be stopped by someone.
        let mut stuck = 0;
        while cursor.position <= limit {
            let node = table.node(cursor.state);
            let language = table.languages[node.language as usize].clone();
            let grammar = &language.grammar;
            let state = &grammar.states[node.state as usize];

            let literal = state.end_literal.as_ref().and_then(|template| {
                let wanted = fill(template, node.remembered.as_deref());
                memchr::memmem::find(&bytes[cursor.position..], wanted.as_bytes())
                    .map(|at| (cursor.position + at, cursor.position + at + wanted.len()))
            });
            let rules = state.rules[cursor.after as usize].as_ref();
            let hit = rules.and_then(|rules| {
                let input = Input::new(bytes).range(cursor.position..limit);
                rules.regex.search(&input)
            });

            let hit = match (hit, literal) {
                (Some(hit), Some((start, _))) if hit.start() < start => hit,
                (_, Some((start, end))) => {
                    cursor.emit(cursor.position, start, state.style);
                    cursor.emit(start, end, state.end_style);
                    cursor.note(start, end, state.end_style, false);
                    cursor.position = end;
                    cursor.state = table.pop(cursor.state);
                    continue;
                }
                (Some(hit), None) => hit,
                (None, None) => {
                    cursor.emit(cursor.position, limit, state.style);
                    cursor.note(cursor.position, limit, state.style, false);
                    cursor.position = limit;
                    return true;
                }
            };

            let rules = rules.expect("there was a hit");
            let (start, end) = (hit.start(), hit.end());
            cursor.emit(cursor.position, start, state.style);
            cursor.note(cursor.position, start, state.style, false);
            let before = cursor.position;
            let end = self.apply(
                table,
                registry,
                cursor,
                &language,
                state,
                rules,
                hit.pattern().as_usize(),
                start..end,
            );
            cursor.position = end;
            if table.node(cursor.state).embed != embed {
                return false;
            }
            let moved = end > before;
            if moved {
                stuck = 0;
            } else {
                stuck += 1;
                if stuck > 8 && end < limit {
                    let next = line.ceil_char_boundary(end + 1).min(limit);
                    cursor.emit(end, next, state.style);
                    cursor.position = next;
                    stuck = 0;
                }
            }
            if cursor.position >= limit && (moved || stuck > 8) {
                return true;
            }
        }
        true
    }

    /// Carries out a rule and returns where it stopped.
    #[expect(clippy::too_many_arguments)]
    fn apply(
        &mut self,
        table: &mut StateTable,
        registry: &Registry,
        cursor: &mut Cursor,
        language: &Arc<Language>,
        state: &State,
        rules: &Arc<RuleSet>,
        pattern: usize,
        range: std::ops::Range<usize>,
    ) -> usize {
        let (start, mut end) = (range.start, range.end);
        let rule = &rules.rules[pattern];
        let needs_groups = !rule.groups.is_empty()
            || rule.remember.is_some()
            || rule.stop_after.is_some()
            || matches!(
                rule.action,
                Action::Embed {
                    language: Embedded::Group(_),
                    ..
                }
            );
        let mut remembered = None;
        let mut embedded: Option<Arc<str>> = None;
        let mut style = rule.style.unwrap_or(state.style);
        if needs_groups {
            let captures = self
                .captures
                .entry(Arc::as_ptr(rules) as usize)
                .or_insert_with(|| rules.regex.create_captures());
            let input = Input::new(cursor.line)
                .range(start..end)
                .anchored(Anchored::Pattern(
                    regex_automata::PatternID::new(pattern).expect("came from a match"),
                ));
            rules.regex.search_captures(&input, captures);
            if let Some(last) = rule.stop_after {
                end = captures.get_group(last).map_or(start, |span| span.end);
            }
            let group = |index: usize| {
                captures
                    .get_group(index)
                    .and_then(|span| cursor.line.get(span.range()))
            };
            remembered = rule
                .remember
                .map(|index| Arc::from(group(index).unwrap_or("")));
            if let Action::Embed {
                language: Embedded::Group(index),
                ..
            } = &rule.action
            {
                embedded = group(*index).map(Arc::from);
            }
            if rule.groups.is_empty() {
                if rule.words {
                    style =
                        word_style(&language.grammar, cursor, start, end).unwrap_or(state.style);
                }
                cursor.emit(start, end, style);
            } else {
                emit_groups(cursor, captures, &rule.groups, style, start, end);
            }
        } else {
            if rule.words {
                style = word_style(&language.grammar, cursor, start, end).unwrap_or(state.style);
            }
            cursor.emit(start, end, style);
        }
        cursor.note(start, end, style, rule.words);

        match &rule.action {
            Action::Stay => {}
            Action::Push(target) => {
                cursor.state = table.push(cursor.state, *target, remembered);
            }
            Action::Set(target) => {
                let below = table.pop(cursor.state);
                cursor.state = table.push(below, *target, remembered);
            }
            Action::Pop => cursor.state = table.pop(cursor.state),
            Action::Embed {
                language: wanted,
                until,
                pop,
            } => {
                let name = match wanted {
                    Embedded::Named(name) => Some(name.clone()),
                    Embedded::Group(_) => embedded,
                };
                let inner = name
                    .and_then(|name| registry.by_name(&name))
                    .unwrap_or_else(Language::plain);
                let owner = table.language_index(language);
                let below = match pop {
                    true => table.pop(cursor.state),
                    false => cursor.state,
                };
                cursor.state = table.push_language(below, &inner, (owner, *until));
                cursor.after = After::Operator;
            }
        }
        end
    }
}

struct EmbedEnd {
    start: usize,
    end: usize,
    state: StateId,
    owner: u16,
    until: u16,
}

fn fill<'a>(template: &'a str, remembered: Option<&str>) -> std::borrow::Cow<'a, str> {
    if template.contains("{}") {
        template.replace("{}", remembered.unwrap_or("")).into()
    } else {
        template.into()
    }
}

fn emit_groups(
    cursor: &mut Cursor,
    captures: &Captures,
    styles: &[Option<Style>],
    base: Style,
    start: usize,
    end: usize,
) {
    let mut position = start;
    for (index, style) in styles.iter().enumerate() {
        let Some(span) = captures.get_group(index + 1) else {
            continue;
        };
        if span.start < position || span.end > end {
            continue;
        }
        cursor.emit(position, span.start, base);
        cursor.emit(span.start, span.end, style.unwrap_or(base));
        position = span.end;
    }
    cursor.emit(position, end, base);
}

/// What a name is, from the word lists first and from how it is written and
/// used after that.
fn word_style(grammar: &Grammar, cursor: &mut Cursor, start: usize, end: usize) -> Option<Style> {
    let word = cursor.line.get(start..end)?;
    let declared = cursor.declares.take();
    let called = || {
        let rest = cursor.line.as_bytes()[end..].trim_ascii_start();
        rest.first() == Some(&b'(')
    };
    if cursor.after_dot
        && let Some(members) = grammar.members
    {
        return Some(match grammar.calls {
            Some(calls) if called() => calls,
            _ => members,
        });
    }

    let folded;
    let key = if grammar.ignore_case {
        folded = word.to_lowercase();
        folded.as_str()
    } else {
        word
    };
    if let Some(&style) = grammar.words.get(key) {
        if let Some(&declares) = grammar.declares.get(key) {
            cursor.declares = Some(declares);
        } else if declared.is_some() {
            // `pub(crate) fn`, `enum class Name`: still waiting for the name.
            cursor.declares = declared;
        }
        return Some(style);
    }
    if declared.is_some() {
        return declared;
    }
    if let Some(calls) = grammar.calls
        && called()
    {
        return Some(calls);
    }
    let first = word.chars().next()?;
    if first.is_uppercase() {
        if grammar.uppercase.is_some() && word.len() > 1 && !word.chars().any(char::is_lowercase) {
            return grammar.uppercase;
        }
        if grammar.capitalized.is_some() {
            return grammar.capitalized;
        }
    }
    None
}

/// Counts the brackets a line leaves open and the ones it closes for earlier
/// lines. What comes after the part that was lexed counts as code.
pub(super) fn bracket_balance<'a>(
    line: &str,
    tokens: &[Token],
    rest: impl Iterator<Item = &'a str>,
) -> (u16, u16) {
    const STEPS: [i8; 256] = {
        let mut steps = [0; 256];
        let brackets = *b"([{)]}";
        let mut index = 0;
        while index < brackets.len() {
            steps[brackets[index] as usize] = if index < 3 { 1 } else { -1 };
            index += 1;
        }
        steps
    };
    let (mut depth, mut lowest) = (0isize, 0isize);
    for (_, byte) in brackets(line, tokens, 0) {
        depth += isize::from(STEPS[usize::from(byte)]);
        lowest = lowest.min(depth);
    }
    for part in rest {
        for byte in part.as_bytes() {
            depth += isize::from(STEPS[usize::from(*byte)]);
            lowest = lowest.min(depth);
        }
    }
    let count = |number: isize| u16::try_from(number).unwrap_or(u16::MAX);
    (count(-lowest), count(depth - lowest))
}

pub(super) fn is_bracket(byte: u8) -> bool {
    matches!(byte, b'(' | b')' | b'[' | b']' | b'{' | b'}')
}

/// The brackets in a part of a line that are code rather than text. The part
/// starts at a column.
pub(super) fn brackets<'a>(
    part: &'a str,
    tokens: &'a [Token],
    column: usize,
) -> impl DoubleEndedIterator<Item = (usize, u8)> + 'a {
    let is_code = move |at: usize| {
        let next = tokens.partition_point(|token| token.end as usize <= at);
        let token = tokens.get(next);
        token.is_none_or(|token| token.start as usize > at || token.style.is_code())
    };
    part.as_bytes()
        .iter()
        .enumerate()
        .filter(|(_, byte)| is_bracket(**byte))
        .map(move |(at, byte)| (column + at, *byte))
        .filter(move |(at, _)| is_code(*at))
}
