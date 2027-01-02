//! What can be set, and the file it is kept in.

use std::{collections::BTreeMap, path::Path};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use toml_edit::{Decor, DocumentMut, Item, Table};

use crate::{
    document::Indent,
    editor::Options,
    encoding::Encoding,
    handwritten::{self, Mistake, NOT_A_NAME, in_plain_words, nothing_called, without_mark},
    line_ending::LineEnding,
    storage::Tidy,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Appearance {
    /// Follows the system between light and dark.
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LineNumbers {
    #[default]
    On,
    /// Counted from the line the caret is on.
    Relative,
    Off,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Invisibles {
    Always,
    /// Only in selected text.
    #[default]
    Selected,
    Never,
}

/// When scroll bars can be seen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ScrollBars {
    /// Like everywhere else on the computer.
    #[default]
    System,
    Always,
    /// While something is scrolled, and where the pointer comes close.
    Scrolling,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Wrap {
    #[default]
    Off,
    Window,
    /// At the column set in `wrap-column`, or the window if that is narrower.
    Column,
}

/// Everything, flat, so that the file reads like a list of switches.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Settings {
    /// Opens what was open last time, unsaved text included.
    pub restore_windows: bool,
    /// Lets other apps and the command line open files as tabs.
    pub open_in_tabs: bool,
    pub confirm_close: bool,
    pub check_for_changes: bool,

    pub appearance: Appearance,
    pub light_theme: String,
    pub dark_theme: String,
    pub font: String,
    pub font_size: f32,
    /// As a multiple of the font size.
    pub line_height: f32,
    pub ligatures: bool,
    pub line_numbers: LineNumbers,
    pub page_margin: bool,
    /// Lines under the text, in themes without them too.
    pub ruled_paper: bool,
    pub document_map: bool,
    pub highlight_current_line: bool,
    pub indent_guides: bool,
    pub invisibles: Invisibles,
    /// Columns to draw a line at.
    pub rulers: Vec<usize>,
    pub scroll_past_end: bool,
    pub scroll_bars: ScrollBars,
    pub blink_caret: bool,

    pub wrap: Wrap,
    pub wrap_column: usize,
    pub tab_width: usize,
    pub indent_with_tabs: bool,
    /// Uses what a file already does instead of the two settings above.
    pub detect_indent: bool,
    pub auto_indent: bool,
    pub auto_close: bool,
    pub continue_lists: bool,
    pub copy_whole_line: bool,
    pub suggest_words: bool,
    pub highlight_same_text: bool,

    /// Keeps a version of a file each time it is saved.
    pub keep_versions: bool,
    pub trim_trailing_blanks: bool,
    pub final_newline: bool,
    pub editor_config: bool,
    pub encoding: String,
    pub line_ending: String,
    pub search_hidden_files: bool,
    pub search_ignored_files: bool,

    /// Languages for file names, such as `"*.conf" = "nginx"`.
    pub file_types: BTreeMap<String, String>,
    /// What is different for one language, by its id.
    pub languages: BTreeMap<String, LanguageSettings>,
    /// Shortcuts by command, such as `sort-lines = "cmd-alt-s"`. An empty one
    /// takes the shortcut away.
    pub shortcuts: BTreeMap<String, Shortcut>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged, expecting = "expected keys in quotes, such as \"ctrl-k\"")]
pub enum Shortcut {
    One(String),
    Several(Vec<String>),
}

impl Shortcut {
    pub fn keys(&self) -> Vec<&str> {
        match self {
            Self::One(keys) => vec![keys.as_str()],
            Self::Several(list) => list.iter().map(String::as_str).collect(),
        }
        .into_iter()
        .filter(|keys| !keys.is_empty())
        .collect()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct LanguageSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tab_width: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub indent_with_tabs: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wrap: Option<Wrap>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trim_trailing_blanks: Option<bool>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            restore_windows: true,
            open_in_tabs: true,
            confirm_close: true,
            check_for_changes: true,
            appearance: Appearance::System,
            light_theme: "Paper".into(),
            dark_theme: "Ink".into(),
            font: "JetBrains Mono".into(),
            font_size: 13.5,
            line_height: 1.63,
            ligatures: true,
            line_numbers: LineNumbers::On,
            page_margin: true,
            ruled_paper: false,
            document_map: true,
            highlight_current_line: true,
            indent_guides: true,
            invisibles: Invisibles::Selected,
            rulers: Vec::new(),
            scroll_past_end: true,
            scroll_bars: ScrollBars::System,
            blink_caret: true,
            wrap: Wrap::Off,
            wrap_column: 80,
            tab_width: 4,
            indent_with_tabs: false,
            detect_indent: true,
            auto_indent: true,
            auto_close: true,
            continue_lists: true,
            copy_whole_line: true,
            suggest_words: true,
            highlight_same_text: true,
            keep_versions: true,
            trim_trailing_blanks: false,
            final_newline: false,
            editor_config: true,
            encoding: "UTF-8".into(),
            line_ending: if cfg!(windows) { "CRLF" } else { "LF" }.into(),
            search_hidden_files: false,
            search_ignored_files: false,
            file_types: BTreeMap::new(),
            languages: BTreeMap::new(),
            shortcuts: BTreeMap::new(),
        }
    }
}

impl Settings {
    /// Keeps numbers within what makes sense, whatever the file says.
    fn checked(mut self) -> Self {
        let finite = |value: f32, default: f32| if value.is_finite() { value } else { default };
        self.font_size = finite(self.font_size, 13.5).clamp(6.0, 72.0);
        self.line_height = finite(self.line_height, 1.63).clamp(1.0, 3.0);
        self.tab_width = self.tab_width.clamp(1, 16);
        self.wrap_column = self.wrap_column.clamp(20, 1000);
        self.rulers.retain(|column| (1..=1000).contains(column));
        self.rulers.truncate(8);
        for own in self.languages.values_mut() {
            own.tab_width = own.tab_width.map(|width| width.clamp(1, 16));
        }
        self
    }

    /// Reads settings, skipping what does not make sense and saying so.
    pub fn parse(source: &str) -> (Self, Vec<Mistake>) {
        let Written {
            source,
            mut document,
            mut mistakes,
        } = read(source);
        let mut tell = |path: &[&str], what: String| {
            let line = handwritten::line_of(&source, path);
            mistakes.push(Mistake { line, what });
        };
        let known = toml_edit::ser::to_document(&Self::default()).unwrap_or_default();
        document.retain(|key, _| {
            let is_known = known.contains_key(key);
            if !is_known {
                let names = known.iter().map(|(key, _)| key);
                tell(&[key], nothing_called(key, names));
            }
            is_known
        });
        let settings = from_document::<Self>(document.clone()).or_else(|_| {
            // One setting at a time, so that a mistake in one keeps the rest.
            let mut right = DocumentMut::new();
            for (key, item) in document.iter() {
                let check = |item: &Item| {
                    let mut alone = DocumentMut::new();
                    alone.insert(key, item.clone());
                    from_document::<Self>(alone).map(drop)
                };
                if let Some(item) = without_mistakes(item, &[key], &check, &mut tell) {
                    right.insert(key, item);
                }
            }
            from_document(right)
        });
        mistakes.sort_by_key(|mistake| mistake.line.unwrap_or(usize::MAX));
        (settings.unwrap_or_default().checked(), mistakes)
    }

    /// The line of a settings file that something is in, see
    /// [`handwritten::line_of`].
    pub fn line_of(source: &str, path: &[&str]) -> Option<usize> {
        handwritten::line_of(&read(source).source, path)
    }

    /// The file with these settings in it. Comments, order and settings that
    /// did not change are left as they were.
    pub fn write_over(&self, source: &str) -> String {
        let mut document = read(source).document;
        let new = toml_edit::ser::to_document(self).unwrap_or_default();
        let default = toml_edit::ser::to_document(&Self::default()).unwrap_or_default();
        let (old, _) = Self::parse(source);
        let old = toml_edit::ser::to_document(&old).unwrap_or_default();
        for (key, item) in new.iter() {
            if plain(old.get(key)) == plain(Some(item)) {
                continue;
            }
            let is_usual = plain(default.get(key)) == plain(Some(item));
            if is_usual && !is_commented(&document, key) {
                document.remove(key);
            } else {
                set(document.as_table_mut(), key, item);
            }
        }
        document.to_string()
    }

    /// What is wrong with the lines that [`Self::write_over`] makes comments of.
    pub fn lost_lines(source: &str) -> Vec<Mistake> {
        read(source).mistakes
    }

    pub fn load(path: &Path) -> (Self, Vec<Mistake>) {
        match std::fs::read_to_string(path) {
            Ok(source) => Self::parse(&source),
            Err(_) => (Self::default(), Vec::new()),
        }
    }

    pub fn indent_for(&self, language: &crate::syntax::Language) -> Indent {
        let own = self.languages.get(&language.id);
        let width = own.and_then(|own| own.tab_width).unwrap_or_else(|| {
            // What the language is usually written with, unless the setting was
            // changed on purpose.
            match language.tab_size {
                Some(width) if self.tab_width == Self::default().tab_width => width,
                _ => self.tab_width,
            }
        });
        let tabs = own
            .and_then(|own| own.indent_with_tabs)
            .or(language.insert_tabs)
            .unwrap_or(self.indent_with_tabs);
        Indent { width, tabs }
    }

    pub fn wrap_for(&self, language: &crate::syntax::Language) -> Wrap {
        let own = self.languages.get(&language.id).and_then(|own| own.wrap);
        own.unwrap_or(self.wrap)
    }

    pub fn tidy_for(&self, language: &crate::syntax::Language) -> Tidy {
        let own = self.languages.get(&language.id);
        Tidy {
            trim_trailing: own
                .and_then(|own| own.trim_trailing_blanks)
                .unwrap_or(self.trim_trailing_blanks),
            final_newline: self.final_newline,
        }
    }

    pub fn options(&self) -> Options {
        Options {
            auto_close: self.auto_close,
            auto_indent: self.auto_indent,
            continue_lists: self.continue_lists,
            copy_whole_line: self.copy_whole_line,
            line_length: self.wrap_column,
            ..Options::default()
        }
    }

    pub fn default_encoding(&self) -> Encoding {
        self.encoding.parse().unwrap_or(Encoding::Utf8)
    }

    pub fn default_line_ending(&self) -> LineEnding {
        [LineEnding::Lf, LineEnding::CrLf, LineEnding::Cr]
            .into_iter()
            .find(|ending| ending.name().eq_ignore_ascii_case(&self.line_ending))
            .unwrap_or_default()
    }
}

fn from_document<T: DeserializeOwned>(document: DocumentMut) -> Result<T, String> {
    toml_edit::de::from_document(document).map_err(|error| {
        let message = error.message().trim().to_owned();
        message.lines().next().unwrap_or_default().to_owned()
    })
}

/// What is right about a setting. Tables are gone through one by one, as most of
/// the time only one thing in them is wrong. `path` is what it is called.
fn without_mistakes(
    item: &Item,
    path: &[&str],
    check: &dyn Fn(&Item) -> Result<(), String>,
    tell: &mut dyn FnMut(&[&str], String),
) -> Option<Item> {
    let Err(mut message) = check(item) else {
        return Some(item.clone());
    };
    let mut right = Table::new();
    let Some(table) = (item.as_table_like()).filter(|_| check(&right.clone().into()).is_ok())
    else {
        if message == NOT_A_NAME
            && let Err(names) = check(&toml_edit::value(""))
        {
            // That says what it could be instead.
            message = names;
        }
        let name = path.join(".");
        tell(path, in_plain_words(&name, item.is_array(), &message));
        return None;
    };
    for (key, part) in table.iter() {
        let check = |part: &Item| {
            let mut all = right.clone();
            all.insert(key, part.clone());
            check(&all.into())
        };
        let path = [path, &[key]].concat();
        if let Some(part) = without_mistakes(part, &path, &check, tell) {
            right.insert(key, part);
        }
    }
    Some(right.into())
}

/// A settings file.
struct Written {
    /// With comments for the lines that make no sense.
    source: String,
    document: DocumentMut,
    mistakes: Vec<Mistake>,
}

/// Makes sense of a file even if there are mistakes in it. Lines that cannot be
/// read become comments, so that a slip costs nothing but the line it is in.
fn read(source: &str) -> Written {
    let source = without_mark(source);
    if let Ok(document) = source.parse::<DocumentMut>() {
        return Written {
            source: source.to_owned(),
            document,
            mistakes: Vec::new(),
        };
    }
    let lines: Vec<&str> = source.split_inclusive('\n').collect();
    let mut good = String::new();
    let mut mistakes: Vec<Mistake> = Vec::new();
    let mut more = 0;
    let mut at = 0;
    while at < lines.len() {
        // Lists may go on over several lines.
        let goes_on = ["[", "{", "\"\"\"", "'''"];
        let most = match goes_on.iter().any(|open| lines[at].contains(open)) {
            true => 40,
            false => 1,
        };
        let mut next = good.clone();
        let (mut mistake, mut unfinished) = (None, None);
        let whole = lines[at..].iter().take(most).position(|line| {
            next.push_str(line);
            let result = next.parse::<DocumentMut>();
            if let Err(error) = &result {
                let (message, span) = (error.message(), error.span().unwrap_or_default());
                // That a bracket is still open may have another reason.
                let first = match handwritten::is_unfinished(message) {
                    true => &mut unfinished,
                    false => &mut mistake,
                };
                first.get_or_insert_with(|| handwritten::mistake(&next, span, message));
            }
            result.is_ok()
        });
        if let Some(count) = whole {
            good = next;
            at += count + 1;
            continue;
        }
        match mistake.or(unfinished).filter(|_| mistakes.is_empty()) {
            Some(mistake) => mistakes.push(mistake),
            None => more += 1,
        }
        // Without its heading, what follows would mean something else.
        let is_heading = |line: &&&str| line.trim_start().starts_with('[');
        let rest = &lines[at + 1..];
        let count = match is_heading(&&lines[at]) {
            true => 1 + rest.iter().take_while(|line| !is_heading(line)).count(),
            false => 1,
        };
        for line in &lines[at..at + count] {
            if !line.trim().is_empty() {
                good.push_str("# ");
            }
            good.push_str(line);
        }
        at += count;
    }
    if more > 0 {
        let more = crate::editor::count(more, "more line", "more lines");
        mistakes.push(format!("{more} could not be read").into());
    }
    Written {
        document: good.parse().unwrap_or_default(),
        source: good,
        mistakes,
    }
}

/// Whether someone wrote something next to a setting, or above it.
fn is_commented(document: &DocumentMut, key: &str) -> bool {
    let has_comment = |decor: &Decor| {
        let parts = [decor.prefix(), decor.suffix()].into_iter().flatten();
        let mut parts = parts.filter_map(|part| part.as_str());
        parts.any(|part| part.contains('#'))
    };
    document.get_key_value(key).is_some_and(|(key, item)| {
        has_comment(key.leaf_decor())
            || match item {
                Item::Value(value) => has_comment(value.decor()),
                Item::Table(table) => has_comment(table.decor()),
                _ => false,
            }
    })
}

/// An item without its comments and spacing, for comparing.
fn plain(item: Option<&Item>) -> Option<String> {
    fn strip(item: &Item) -> String {
        match item {
            Item::Table(table) => strip_table(table),
            Item::Value(toml_edit::Value::InlineTable(table)) => {
                strip_table(&table.clone().into_table())
            }
            Item::Value(toml_edit::Value::Array(list)) => {
                let list: Vec<String> = list
                    .iter()
                    .map(|value| strip(&Item::Value(value.clone())))
                    .collect();
                format!("[{}]", list.join(","))
            }
            Item::Value(value) => {
                let mut value = value.clone();
                value.decor_mut().clear();
                value.to_string().trim().to_owned()
            }
            Item::ArrayOfTables(list) => list.iter().map(strip_table).collect(),
            Item::None => String::new(),
        }
    }
    fn strip_table(table: &Table) -> String {
        let mut entries: Vec<String> = table
            .iter()
            .map(|(key, item)| format!("{key}={}", strip(item)))
            .collect();
        entries.sort();
        format!("{{{}}}", entries.join(","))
    }
    item.map(strip)
}

/// Puts a value in, keeping the comment beside the old one.
fn set(table: &mut Table, key: &str, item: &Item) {
    match item {
        Item::Value(toml_edit::Value::InlineTable(new)) => {
            set(table, key, &Item::Table(new.clone().into_table()));
        }
        Item::Table(new) => {
            let entry = table.entry(key).or_insert_with(|| {
                let mut table = Table::new();
                // No heading for what has nothing but tables in it.
                table.set_implicit(true);
                Item::Table(table)
            });
            let Some(old) = entry.as_table_mut() else {
                *entry = item.clone();
                return;
            };
            let gone: Vec<String> = old
                .iter()
                .map(|(key, _)| key.to_owned())
                .filter(|key| !new.contains_key(key))
                .collect();
            for key in gone {
                old.remove(&key);
            }
            for (key, item) in new {
                if plain(old.get(key)) != plain(Some(item)) {
                    set(old, key, item);
                }
            }
        }
        Item::Value(new) => match table.get_mut(key) {
            Some(Item::Value(old)) => {
                let decor = old.decor().clone();
                *old = new.clone();
                *old.decor_mut() = decor;
            }
            _ => {
                table.insert(key, item.clone());
            }
        },
        _ => {
            table.insert(key, item.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_keeps_its_comments() {
        let source = "# My settings\nfont-size = 15 # easier to read\ntab-width = 2\n\n[file-types]\n\"*.conf\" = \"nginx\" # servers\n";
        let (mut settings, problems) = Settings::parse(source);
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!((settings.font_size, settings.tab_width), (15.0, 2));
        assert_eq!(settings.write_over(source), source);

        settings.font_size = 16.0;
        settings.tab_width = 4;
        settings.light_theme = "Steno".into();
        settings
            .file_types
            .insert("Jenkinsfile".into(), "groovy".into());
        let written = settings.write_over(source);
        assert!(
            written.starts_with("# My settings\nfont-size = 16.0 # easier to read\n"),
            "{written}"
        );
        assert!(written.contains("\"*.conf\" = \"nginx\" # servers"));
        assert!(written.contains("light-theme = \"Steno\""));
        // Back to what is usual: no need to mention it.
        assert!(!written.contains("tab-width"));
        assert_eq!(Settings::parse(&written), (settings, Vec::new()));
        // Unless someone wrote something about it.
        let written = Settings::default().write_over(source);
        assert!(
            written.starts_with("# My settings\nfont-size = 13.5 # easier to read\n"),
            "{written}"
        );
    }

    fn parse(source: &str) -> (Settings, Vec<String>) {
        let (settings, mistakes) = Settings::parse(source);
        let mistakes = mistakes.iter().map(ToString::to_string);
        (settings, mistakes.collect())
    }

    #[test]
    fn mistakes_cost_only_the_setting_they_are_in() {
        let (settings, problems) =
            parse("font-size = 'big'\ntab-width = 3\nfoo = 1\nline-height = 90\n");
        assert_eq!(settings.tab_width, 3);
        assert_eq!(settings.font_size, 13.5);
        assert_eq!(settings.line_height, 3.0);
        assert_eq!(
            problems,
            [
                "Line 1: “font-size” has to be a number",
                "Line 3: There is nothing called “foo”",
            ]
        );
    }

    #[test]
    fn a_mistake_in_a_table_costs_only_its_line() {
        let source = "ruled-papre = true\n[shortcuts]\nundo = 5\nredo = 'ctrl-y'\ncut = ['a', 1]\n\
            [languages.go]\ntab-width = 'x'\nwrap = 'window'\ntab-witdh = 3\n\
            [languages]\nrust = 3\n[file-types]\n'*.a' = 3\n'*.b' = 'nginx'\n";
        let (settings, problems) = parse(source);
        assert_eq!(
            problems,
            [
                "Line 1: There is nothing called “ruled-papre”. Did you mean “ruled-paper”?",
                "Line 3: “shortcuts.undo” has to be keys in quotes, such as \"ctrl-k\"",
                "Line 5: Each one in “shortcuts.cut” has to be keys in quotes, such as \"ctrl-k\"",
                "Line 7: “languages.go.tab-width” has to be a whole number",
                "Line 9: There is nothing called “tab-witdh”. Did you mean “tab-width”?",
                "Line 11: “languages.rust” has to be a heading in brackets with lines below it",
                "Line 13: “file-types.*.a” has to be text in quotes",
            ]
        );
        assert_eq!(settings.shortcuts.len(), 1);
        assert_eq!(settings.shortcuts["redo"].keys(), ["ctrl-y"]);
        assert_eq!(settings.languages["go"].wrap, Some(Wrap::Window));
        assert_eq!(settings.languages.len(), 1);
        assert_eq!(settings.file_types["*.b"], "nginx");
        // The same as a whole, and with a list where one thing is wrong.
        for (source, problem) in [
            (
                "languages = 3",
                "“languages” has to be a heading in brackets with lines below it",
            ),
            ("font-size = { a = 1 }", "“font-size” has to be a number"),
            (
                "rulers = [80, 'x']",
                "Each one in “rulers” has to be a whole number",
            ),
            ("rulers = 80", "“rulers” has to be a list in brackets"),
            ("wrap = 'on'", "“wrap” can be “off”, “window” or “column”"),
            ("wrap = true", "“wrap” can be “off”, “window” or “column”"),
            (
                "tab-width = 2\ntab-width = 3",
                "Line 2: “tab-width” is there twice",
            ),
        ] {
            let told = parse(source).1;
            let told = told.iter().map(|told| told.trim_start_matches("Line 1: "));
            assert_eq!(told.collect::<Vec<_>>(), [problem], "{source}");
        }
    }

    #[test]
    fn a_slip_costs_only_its_line() {
        let source = "\u{feff}# Mine\ntab-width = 3\nfont = \nrulers = [\n  80,\n  100, # wide\n]\nna\n\
            tab-width = 5\n[languages.go]\nwrap = 'window'\n[languages.rust\ntab-width = 7\n\n\
            [file-types]\n\"*.conf\" = \"nginx\"\n";
        let (mut settings, problems) = parse(source);
        assert_eq!(
            problems[0],
            "Line 3: There is nothing after the equals sign"
        );
        assert_eq!(problems[1], "3 more lines could not be read");
        // In a list over several lines as well.
        for (source, problem) in [
            (
                "tab-width = 3\nrulers = [\n  80,\n  wide,\n]\n",
                "Line 4: “wide” has to be in quotes",
            ),
            (
                "tab-width = 3\nrulers = [80, 100\nfont = 'x'\n",
                "Line 2: A comma or a closing bracket is missing",
            ),
            (
                "tab-width = 3\nrulers = [\n  80,\n  100\n",
                "Line 2: A closing bracket is missing",
            ),
        ] {
            let (settings, problems) = parse(source);
            assert_eq!(problems[0], problem);
            assert_eq!(settings.tab_width, 3);
        }
        assert_eq!(settings.tab_width, 3);
        assert_eq!(settings.rulers, [80, 100]);
        assert_eq!(settings.languages["go"].wrap, Some(Wrap::Window));
        assert!(!settings.languages.contains_key("rust"));
        assert_eq!(settings.file_types["*.conf"], "nginx");
        let line_of = |path: &[&str]| Settings::line_of(source, path);
        assert_eq!(line_of(&["file-types", "*.conf"]), Some(16));
        assert_eq!(line_of(&["languages", "rust"]), Some(10));

        // Nothing is thrown away when a setting is changed from the window.
        settings.tab_width = 4;
        settings.blink_caret = false;
        let written = settings.write_over(source);
        for kept in [
            "# Mine\n",
            "# font = \n",
            "# wide\n",
            "# na\n",
            "# tab-width = 5\n",
            "# [languages.rust\n# tab-width = 7\n",
            "blink-caret = false\n",
        ] {
            assert!(written.contains(kept), "{kept:?} is not in {written}");
        }
        assert_eq!(Settings::parse(&written), (settings, Vec::new()));
    }

    #[test]
    fn nonsense_is_kept_as_comments() {
        let source = "{ \"a\": [1,\n2], 'x\n\"\"\"\n\n= 3\nü";
        let (settings, problems) = Settings::parse(source);
        assert_eq!(settings, Settings::default());
        assert_eq!(problems.len(), 2, "{problems:?}");
        let other = Settings {
            tab_width: 2,
            ..Settings::default()
        };
        let written = other.write_over(source);
        assert!(
            source.lines().all(|line| written.contains(line)),
            "{written}"
        );
        assert_eq!(Settings::parse(&written), (other, Vec::new()));
    }

    #[test]
    fn a_language_can_have_its_own() {
        let (settings, problems) = Settings::parse(
            "[languages.go]\ntab-width = 8\nwrap = 'window'\n[shortcuts]\nsort-lines = 'cmd-k s'\nundo = ['cmd-z', '']\n",
        );
        assert!(problems.is_empty(), "{problems:?}");
        let registry = crate::syntax::Registry::builtin();
        let go = registry.by_name("go").unwrap();
        assert_eq!(
            settings.indent_for(&go),
            Indent {
                width: 8,
                tabs: true
            }
        );
        assert_eq!(settings.wrap_for(&go), Wrap::Window);
        let json = registry.by_name("json").unwrap();
        assert_eq!(settings.indent_for(&json).width, 2);
        assert_eq!(settings.shortcuts["undo"].keys(), ["cmd-z"]);
        let written = settings.write_over("");
        assert_eq!(Settings::parse(&written).0, settings, "{written}");
    }
}
