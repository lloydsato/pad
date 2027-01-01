//! Pieces of text to insert, with places in them to fill in.

use std::{collections::BTreeMap, ops::Range};

use serde::Deserialize;

/// A snippet as it is written in a file.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Snippet {
    #[serde(default)]
    pub name: String,
    /// What to type before Tab to get it.
    #[serde(default)]
    pub trigger: Option<String>,
    /// The languages it is for, by id. All of them if there are none.
    #[serde(default)]
    pub languages: Vec<String>,
    /// The text. `$1`, `$2` … are places to go to with Tab, `${1:name}` comes
    /// with a suggestion, `$0` is where the caret ends up, and `$DATE`,
    /// `$SELECTION` and so on are filled in. `$$` is a dollar sign.
    pub text: String,
}

impl Snippet {
    pub fn fits(&self, language: &str) -> bool {
        self.languages.is_empty() || self.languages.iter().any(|known| known == language)
    }
}

/// Reads a file of snippets: a table for each, named after the snippet.
pub fn parse(source: &str) -> Result<Vec<Snippet>, String> {
    let file: BTreeMap<String, Snippet> =
        toml::from_str(source).map_err(|error| error.message().to_owned())?;
    Ok(file
        .into_iter()
        .map(|(name, mut snippet)| {
            if snippet.name.is_empty() {
                snippet.name = name;
            }
            snippet
        })
        .collect())
}

/// The snippets there are without anyone having written one.
pub fn built_in() -> Vec<Snippet> {
    parse(include_str!("../snippets.toml")).expect("the built-in snippets are valid")
}

/// A snippet with everything filled in, ready to insert.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Expanded {
    pub text: String,
    /// The places to go through, in order, each with every spot it is at. The
    /// last one is where the caret ends up.
    pub stops: Vec<Vec<Range<usize>>>,
}

/// Fills in a snippet. Lines after the first are indented like the line it is
/// inserted in, and tabs become whatever the document indents with.
pub fn expand(
    template: &str,
    indentation: &str,
    unit: &str,
    line_ending: &str,
    value: &dyn Fn(&str) -> Option<String>,
) -> Expanded {
    let mut writer = Writer {
        text: String::new(),
        stops: BTreeMap::new(),
        defaults: BTreeMap::new(),
        indentation,
        unit,
        line_ending,
        value,
    };
    writer.write(template, 0);
    let end = writer.text.len();
    let mut stops = writer.stops;
    let last = stops.remove(&0).unwrap_or_else(|| vec![end..end]);
    let mut stops: Vec<Vec<Range<usize>>> = stops.into_values().collect();
    stops.push(last);
    Expanded {
        text: writer.text,
        stops,
    }
}

struct Writer<'a> {
    text: String,
    stops: BTreeMap<usize, Vec<Range<usize>>>,
    /// What the first spot of a place suggests, which the others repeat.
    defaults: BTreeMap<usize, String>,
    indentation: &'a str,
    unit: &'a str,
    line_ending: &'a str,
    value: &'a dyn Fn(&str) -> Option<String>,
}

impl Writer<'_> {
    fn write(&mut self, template: &str, depth: usize) {
        let mut rest = template;
        while let Some(at) = rest.find(['$', '\n', '\t', '\r']) {
            self.text.push_str(&rest[..at]);
            let special = rest.as_bytes()[at];
            rest = &rest[at + 1..];
            match special {
                b'\n' => {
                    self.text.push_str(self.line_ending);
                    self.text.push_str(self.indentation);
                }
                b'\t' => self.text.push_str(self.unit),
                b'\r' => {}
                _ => rest = self.place(rest, depth),
            }
        }
        self.text.push_str(rest);
    }

    /// Writes what a dollar sign stands for and returns what comes after it.
    fn place<'t>(&mut self, rest: &'t str, depth: usize) -> &'t str {
        if let Some(rest) = rest.strip_prefix('$') {
            self.text.push('$');
            return rest;
        }
        let (name, default, after) = match rest.strip_prefix('{') {
            Some(inner) => {
                let Some(end) = closing_brace(inner) else {
                    self.text.push('$');
                    return rest;
                };
                let (name, default) = match inner[..end].split_once(':') {
                    Some((name, default)) => (name, Some(default)),
                    None => (&inner[..end], None),
                };
                (name, default, &inner[end + 1..])
            }
            None => {
                let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
                let letters = rest
                    .bytes()
                    .take_while(|byte| byte.is_ascii_uppercase() || *byte == b'_')
                    .count();
                let end = digits.max(letters);
                (&rest[..end], None, &rest[end..])
            }
        };
        if let Ok(number) = name.parse::<usize>() {
            let start = self.text.len();
            match default {
                // Places inside of places are written out, but only so deep.
                Some(default) if depth < 8 => {
                    self.write(default, depth + 1);
                    let written = self.text[start..].to_owned();
                    self.defaults.entry(number).or_insert(written);
                }
                _ => {
                    if let Some(known) = self.defaults.get(&number) {
                        self.text.push_str(known);
                    }
                }
            }
            let range = start..self.text.len();
            self.stops.entry(number).or_default().push(range);
            return after;
        }
        match (self.value)(name) {
            Some(value) if !name.is_empty() && !(value.is_empty() && default.is_some()) => {
                self.text.push_str(&value);
            }
            _ => match default {
                Some(default) if depth < 8 => self.write(default, depth + 1),
                _ => {
                    // Nothing that is known: the text is meant as it is.
                    self.text.push('$');
                    return rest;
                }
            },
        }
        after
    }
}

/// Where the brace that belongs to an already opened one is.
fn closing_brace(text: &str) -> Option<usize> {
    let mut depth = 0;
    for (at, byte) in text.bytes().enumerate() {
        match byte {
            b'{' => depth += 1,
            b'}' if depth == 0 => return Some(at),
            b'}' => depth -= 1,
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filled(template: &str) -> Expanded {
        expand(template, "  ", "    ", "\n", &|name| match name {
            "DATE" => Some("2027-01-01".into()),
            "SELECTION" => Some(String::new()),
            _ => None,
        })
    }

    #[test]
    fn places_and_values() {
        let result = filled("for ${1:i} in $2 { $1 $0 }");
        assert_eq!(result.text, "for i in  { i  }");
        assert_eq!(result.stops, [vec![4..5, 12..13], vec![9..9], vec![14..14]]);
        assert_eq!(filled("$DATE!").text, "2027-01-01!");
        assert_eq!(filled("$DATE!").stops, [vec![11..11]]);
    }

    #[test]
    fn lines_follow_the_indentation() {
        let result = filled("if x {\n\t$0\n}");
        assert_eq!(result.text, "if x {\n      \n  }");
        assert_eq!(result.stops, [vec![13..13]]);
    }

    #[test]
    fn defaults_inside_of_defaults() {
        let result = filled("${1:a ${2:b} c}");
        assert_eq!(result.text, "a b c");
        assert_eq!(result.stops, [vec![0..5], vec![2..3], vec![5..5]]);
        assert_eq!(filled("${SELECTION:nothing}").text, "nothing");
    }

    #[test]
    fn what_is_not_known_stays() {
        assert_eq!(
            filled("cost $$5 $x ${y $UNKNOWN").text,
            "cost $5 $x ${y $UNKNOWN"
        );
        assert_eq!(filled("$").text, "$");
    }

    #[test]
    fn built_in_ones_work_everywhere() {
        let registry = crate::syntax::Registry::builtin();
        for snippet in built_in() {
            for language in &snippet.languages {
                assert!(registry.by_name(language).is_some(), "{language}");
            }
            let result = filled(&snippet.text);
            for range in result.stops.iter().flatten() {
                assert!(
                    result.text.is_char_boundary(range.start),
                    "{}",
                    snippet.name
                );
                assert!(result.text.is_char_boundary(range.end), "{}", snippet.name);
            }
        }
    }

    #[test]
    fn files_are_read() {
        let list = parse("[\"My one\"]\ntrigger = \"my\"\ntext = \"hello $1\"\n").unwrap();
        assert_eq!(list[0].name, "My one");
        assert!(list[0].fits("rust"));
        assert!(parse("[a]\ntxt = 1").is_err());
    }
}
