//! The languages OpenPad++ knows, and working out which one a file is written in.

use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Arc, OnceLock},
};

use regex::bytes::Regex;
use rustc_hash::FxHashMap;

use super::{Language, LanguageError, LanguageFile, language::Fault, languages::BUILTIN};
use crate::handwritten::did_you_mean;

pub struct Registry {
    entries: Vec<Entry>,
    names: FxHashMap<String, usize>,
    extensions: FxHashMap<String, usize>,
    filenames: FxHashMap<String, usize>,
    first_lines: Vec<(Regex, usize)>,
}

struct Entry {
    id: String,
    name: String,
    hidden: bool,
    file: LanguageFile,
    compiled: OnceLock<Result<Arc<Language>, LanguageError>>,
}

impl Registry {
    /// Only the languages that come with OpenPad++.
    pub fn builtin() -> Arc<Self> {
        static BUILTIN: OnceLock<Arc<Registry>> = OnceLock::new();
        BUILTIN
            .get_or_init(|| {
                let (registry, errors) = Self::new([]);
                debug_assert!(errors.is_empty(), "{errors:?}");
                Arc::new(registry)
            })
            .clone()
    }

    /// The built-in languages and the user's own, given as an id and TOML.
    /// A definition with a mistake in it is reported and left out. If it was
    /// meant to take the place of a built-in one, that stays.
    pub fn new(custom: impl IntoIterator<Item = (String, String)>) -> (Self, Vec<LanguageError>) {
        let mut errors = Vec::new();
        let mut files = Files::new();
        for (id, source) in BUILTIN {
            match LanguageFile::parse(id, source) {
                Ok(file) => {
                    files.insert((*id).to_owned(), file);
                }
                Err(error) => errors.push(error),
            }
        }
        let builtin = files.clone();
        let mut own = Vec::new();
        // Those of one's own that cannot be used.
        let mut gone: Vec<String> = Vec::new();
        for (id, source) in custom {
            match LanguageFile::parse(&id, &source) {
                Ok(file) => {
                    files.insert(id.clone(), file);
                    own.push((id, source));
                }
                Err(error) => {
                    errors.push(error);
                    gone.extend((!builtin.contains_key(&id)).then_some(id));
                }
            }
        }
        // What comes with OpenPad++ is put together when it is needed, and tests see
        // to it that this works. Those that others start from go first.
        let works = |id: &str, files: &Files| {
            let file = resolve(id, files, &builtin, 0)?;
            Language::compile(id, file).map(drop)
        };
        own.sort_by_key(|(id, _)| bases(id, &files).len());
        for (id, source) in &own {
            let Err(fault) = works(id, &files) else {
                continue;
            };
            // One mistake is told once, not for everything that starts from it.
            if bases(id, &files).iter().all(|base| !gone.contains(base)) {
                errors.push(LanguageError {
                    language: id.clone(),
                    mistake: fault.in_file(source),
                });
            }
            match builtin.get(id) {
                Some(file) => files.insert(id.clone(), file.clone()),
                None => {
                    gone.push(id.clone());
                    files.remove(id)
                }
            };
        }
        // Others may not go together with what someone made of their base.
        let is_own = |id: &String| own.iter().any(|(own, _)| own == id);
        let others = builtin.keys().filter(|id| !is_own(id));
        let fixed: Vec<&String> = others
            .filter(|id| bases(id, &files).iter().any(is_own) && works(id, &files).is_err())
            .collect();

        let mut registry = Self {
            entries: Vec::new(),
            names: FxHashMap::default(),
            extensions: FxHashMap::default(),
            filenames: FxHashMap::default(),
            first_lines: Vec::new(),
        };
        for id in files.keys() {
            let files = if fixed.contains(&id) {
                &builtin
            } else {
                &files
            };
            match resolve(id, files, &builtin, 0) {
                Ok(file) => registry.add(id.clone(), file),
                Err(fault) => errors.push(LanguageError {
                    language: id.clone(),
                    mistake: fault.in_file(""),
                }),
            }
        }
        registry
            .entries
            .sort_by_cached_key(|entry| entry.name.to_lowercase());
        registry.index(&is_own);
        (registry, errors)
    }

    fn add(&mut self, id: String, file: LanguageFile) {
        self.entries.push(Entry {
            id,
            name: file.name.clone(),
            hidden: file.hidden,
            file,
            compiled: OnceLock::new(),
        });
    }

    fn index(&mut self, is_own: &dyn Fn(&String) -> bool) {
        let entries = || self.entries.iter().enumerate();
        // What someone made goes before what comes with OpenPad++.
        let own = entries().filter(|(_, entry)| is_own(&entry.id));
        let others = entries().filter(|(_, entry)| !is_own(&entry.id));
        let in_order: Vec<(usize, &Entry)> = own.chain(others).collect();
        for &(index, entry) in &in_order {
            self.names.insert(entry.id.clone(), index);
            for filename in &entry.file.filenames {
                let filename = filename.to_lowercase();
                self.filenames.entry(filename).or_insert(index);
            }
            for extension in &entry.file.extensions {
                let extension = extension.to_lowercase();
                self.extensions.entry(extension).or_insert(index);
            }
            if let Some(pattern) = &entry.file.first_line
                && let Ok(pattern) = Regex::new(pattern)
            {
                self.first_lines.push((pattern, index));
            }
        }
        for (index, entry) in in_order {
            let others = entry.file.aliases.iter().chain(&entry.file.extensions);
            for name in others.map(|name| name.to_lowercase()) {
                self.names.entry(name).or_insert(index);
            }
            self.names.entry(entry.name.to_lowercase()).or_insert(index);
        }
    }

    /// Ids and names of everything a menu should offer, by name.
    pub fn list(&self) -> impl Iterator<Item = (&str, &str)> {
        self.entries
            .iter()
            .filter(|entry| !entry.hidden)
            .map(|entry| (entry.id.as_str(), entry.name.as_str()))
    }

    /// Extensions a language is known by, for file dialogs and settings.
    pub fn extensions(&self, id: &str) -> &[String] {
        self.names
            .get(id)
            .map_or(&[], |&index| &self.entries[index].file.extensions)
    }

    /// Finds a language by id, name, alias or extension.
    pub fn by_name(&self, name: &str) -> Option<Arc<Language>> {
        match self.index_of(name)? {
            Some(index) => self.compile(index).ok(),
            None => Some(Language::plain()),
        }
    }

    /// The same, if only its id is of interest.
    pub fn id_of(&self, name: &str) -> Option<&str> {
        let index = self.index_of(name)?;
        Some(index.map_or("text", |index| &self.entries[index].id))
    }

    /// Where a language is. Plain text is known, but is none of them.
    fn index_of(&self, name: &str) -> Option<Option<usize>> {
        let lower = name.to_lowercase();
        if matches!(&*lower, "text" | "plain" | "plain text" | "txt") {
            return Some(None);
        }
        let index = self.names.get(name).or_else(|| self.names.get(&lower))?;
        Some(Some(*index))
    }

    fn compile(&self, index: usize) -> Result<Arc<Language>, &LanguageError> {
        let entry = &self.entries[index];
        entry
            .compiled
            .get_or_init(|| {
                let language = Language::compile(&entry.id, entry.file.clone());
                language.map(Arc::new).map_err(|fault| {
                    let mut builtin = BUILTIN.iter().filter(|(id, _)| *id == entry.id);
                    LanguageError {
                        language: entry.id.clone(),
                        mistake: fault.in_file(builtin.next().map_or("", |(_, source)| source)),
                    }
                })
            })
            .as_ref()
            .cloned()
    }

    /// Compiles a language now and says what is wrong with it, if anything.
    pub fn check(&self, id: &str) -> Result<Arc<Language>, String> {
        let index = self
            .names
            .get(id)
            .ok_or_else(|| format!("There is no language called “{id}”"))?;
        self.compile(*index).map_err(ToString::to_string)
    }

    /// Works out a file's language from its name, or failing that from its
    /// first line.
    pub fn detect(&self, path: Option<&Path>, first_line: &str) -> Arc<Language> {
        self.detect_index(path, first_line)
            .and_then(|index| self.compile(index).ok())
            .unwrap_or_else(Language::plain)
    }

    fn detect_index(&self, path: Option<&Path>, first_line: &str) -> Option<usize> {
        let name = path
            .and_then(Path::file_name)
            .map(|name| name.to_string_lossy().to_lowercase());
        if let Some(mut name) = name.as_deref() {
            loop {
                if let Some(&index) = self.filenames.get(name) {
                    return Some(index);
                }
                // `app.blade.php` is Blade before it is PHP.
                let mut rest = name;
                while let Some((_, extension)) = rest.split_once('.') {
                    if let Some(&index) = self.extensions.get(extension) {
                        return Some(index);
                    }
                    rest = extension;
                }
                // `config.json.bak` is still JSON.
                match WRAPPERS.iter().find_map(|end| name.strip_suffix(end)) {
                    Some(inner) if !inner.is_empty() => name = inner,
                    _ => break,
                }
            }
        }

        if let Some(index) = interpreter(first_line)
            .or_else(|| modeline(first_line))
            .and_then(|name| self.names.get(&name.to_lowercase()))
        {
            return Some(*index);
        }
        self.first_lines
            .iter()
            .find(|(pattern, _)| pattern.is_match(first_line.as_bytes()))
            .map(|(_, index)| *index)
    }
}

const WRAPPERS: &[&str] = &[
    "~",
    ".bak",
    ".backup",
    ".orig",
    ".old",
    ".new",
    ".tmp",
    ".swp",
    ".in",
    ".dist",
    ".example",
    ".sample",
    ".template",
    ".tmpl",
    ".default",
    ".disabled",
];

/// `#!/usr/bin/env -S python3 -u` runs `python`.
fn interpreter(first_line: &str) -> Option<&str> {
    let command = first_line.strip_prefix("#!")?;
    let mut words = command.split_whitespace();
    let program = words.next()?;
    let mut name = program.rsplit('/').next()?;
    if name == "env" {
        name = words.find(|word| !word.starts_with('-') && !word.contains('='))?;
        name = name.rsplit('/').next()?;
    }
    Some(name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.'))
}

/// `-*- mode: ruby -*-` and `vim: set ft=ruby:`.
fn modeline(line: &str) -> Option<&str> {
    if let Some((_, rest)) = line.split_once("-*-")
        && let Some((inside, _)) = rest.split_once("-*-")
    {
        let mode = inside
            .split(';')
            .find_map(|part| part.trim().strip_prefix("mode:"))
            .unwrap_or(inside);
        return Some(mode.trim());
    }
    let (_, rest) = line.split_once("vim:")?;
    rest.split([' ', ':']).find_map(|part| {
        part.strip_prefix("ft=")
            .or_else(|| part.strip_prefix("filetype="))
            .or_else(|| part.strip_prefix("syntax="))
    })
}

/// Definitions by their ids.
type Files = BTreeMap<String, LanguageFile>;

/// What a language starts from, and what that starts from.
fn bases(id: &str, files: &Files) -> Vec<String> {
    let mut bases: Vec<String> = Vec::new();
    let mut here = id;
    while let Some(base) = files.get(here).and_then(|file| file.extends.as_ref())
        && base != here
        && !bases.contains(base)
    {
        bases.push(base.clone());
        here = base;
    }
    bases
}

/// A definition, with everything that it takes over from others.
fn resolve(id: &str, files: &Files, builtin: &Files, depth: usize) -> Result<LanguageFile, Fault> {
    let fail = |what: String| Fault::new(&["extends"], what);
    let file = files.get(id).cloned().unwrap_or_default();
    let Some(base) = file.extends.clone() else {
        return Ok(file);
    };
    if depth > 8 {
        return Err(fail(format!("It starts from itself, by way of “{base}”")));
    }
    // A file called rust.toml that extends rust means the built-in one.
    let pool = if base == id { builtin } else { files };
    if !pool.contains_key(&base) {
        let guess = did_you_mean(&base, pool.keys().map(String::as_str));
        let what = format!("There is no language “{base}” to start from{guess}");
        return Err(fail(what));
    }
    Ok(file.over(resolve(&base, pool, builtin, depth + 1)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn detect(path: &str, first_line: &str) -> String {
        Registry::builtin()
            .detect(Some(Path::new(path)), first_line)
            .id
            .clone()
    }

    #[test]
    fn every_language_compiles() {
        let (registry, errors) = Registry::new([]);
        assert!(errors.is_empty(), "{errors:#?}");
        for entry in &registry.entries {
            if let Err(error) = registry.check(&entry.id) {
                panic!("{error}");
            }
        }
    }

    #[test]
    fn mistakes_are_told_in_plain_words() {
        for (source, expected) in [
            (
                "nmae = 'A'",
                "Line 1: There is nothing called “nmae”. Did you mean “name”?",
            ),
            (
                "tab_size = 2",
                "Line 1: There is nothing called “tab_size”. Did you mean “tab-size”?",
            ),
            ("name = 3", "Line 1: “name” has to be text in quotes"),
            (
                "line-comment = 3",
                "Line 1: “line-comment” has to be text in quotes, or a list of it",
            ),
            (
                "folding = 'x'",
                "Line 1: “folding” can be “brackets”, “indent” or “headings”",
            ),
            (
                "extends = 'pyhton'",
                "Line 1: There is no language “pyhton” to start from. Did you mean “python”?",
            ),
            (
                "extends = 'own'",
                "Line 1: There is no language “own” to start from",
            ),
            (
                "\nfirst-line = '('",
                "Line 2: The pattern “(” is not right. Unclosed group",
            ),
            (
                "auto-close = ['()',\n'abc']",
                "Line 1: “auto-close” takes pairs like “()”, and “abc” is not one",
            ),
            (
                "indent-after = '*'",
                "Line 1: The pattern “*” is not right. Repetition operator missing expression",
            ),
            (
                "calls = 'funtcion'",
                "Line 1: There is no kind of text called “funtcion”. Did you mean “function”?",
            ),
            (
                "[words]\nkeyword = 'do'\nkeywrod = 'if'",
                "Line 3: There is no kind of text called “keywrod”. Did you mean “keyword”?",
            ),
            (
                "[declares]\nclass = 'typ'",
                "Line 2: There is no kind of text called “typ”. Did you mean “type”?",
            ),
            (
                "[[rules]]\nmatch = 'a'\n[[rules]]\nstyle = 'text'\nmatch = '[a'",
                "Line 5: The pattern “[a” is not right. Unclosed character class",
            ),
            (
                "[[rules]]\nmatch = 'a'\n\n[[rules]]\nstyle = 'text'",
                "Line 4: This rule has no “match”",
            ),
            (
                "[[rules]]\nmatch = 'a'\nstyle = 'sting'",
                "Line 3: There is no kind of text called “sting”. Did you mean “string”?",
            ),
            (
                "[[rules]]\nmatch = '(a)(b)'\nstyles = ['text', 'nubmer']",
                "Line 3: There is no kind of text called “nubmer”. Did you mean “number”?",
            ),
            (
                "[[rules]]\nmatch = 'a'\npush = 'texts'\n[states.text]\nend = 'b'",
                "Line 3: There is no state called “texts”. Did you mean “text”?",
            ),
            (
                "[states.text]\nend = 'b)'",
                "Line 2: The pattern “b)” is not right. Unopened group",
            ),
            (
                "[states.text]\ninclude = ['txet']",
                "Line 2: There is no state called “txet”. Did you mean “text”?",
            ),
            (
                "[states.text]\nend = 'b'\n[[states.text.rules]]\nmatch = 'a'\nset = 'c'",
                "Line 5: There is no state called “c”",
            ),
            (
                "[states.text]\nrules = [\n  { match = 'a' },\n  { match = 'b{2,1}' },\n]",
                "Line 4: The pattern “b{2,1}” is not right. Invalid repetition count range, \
                 the start must be <= the end",
            ),
            (
                "[[everywhere]]\nmatch = 'a'\nembed = 'css'",
                "Line 3: “embed” needs an “until” for where it ends",
            ),
            (
                "[[symbols]]\nkind = 'funtion'\nmatch = 'a'",
                "Line 2: There is no kind of symbol called “funtion”. Did you mean “function”?",
            ),
            (
                "[[symbols]]\nkind = 'function'\nmatch = 'a'",
                "Line 3: The pattern of a symbol needs a group called “name”",
            ),
        ] {
            let (registry, errors) = Registry::new([("own".to_owned(), source.to_owned())]);
            let told = errors.iter().map(|error| error.mistake.to_string());
            assert_eq!(told.collect::<Vec<_>>(), [expected], "{source}");
            assert!(registry.by_name("own").is_none());
            assert!(registry.by_name("rust").is_some());
        }
    }

    #[test]
    fn what_comes_with_openpad_stays_if_ones_own_is_wrong() {
        let wrong = "name = 'Mine'\nextensions = ['rs']\n[[rules]]\nmatch = '('\n";
        let (registry, errors) = Registry::new([("rust".to_owned(), wrong.to_owned())]);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(registry.detect(Some(Path::new("a.rs")), "").name, "Rust");
        // One that is right takes its place, and so does what starts from it.
        let right = "name = 'Mine'\nextends = 'rust'\nextensions = ['rs']\ntab-size = 0\n";
        let (registry, errors) = Registry::new([("rust".to_owned(), right.to_owned())]);
        assert!(errors.is_empty(), "{errors:?}");
        let mine = registry.detect(Some(Path::new("a.rs")), "");
        assert_eq!((mine.name.as_str(), mine.tab_size), ("Mine", Some(1)));
    }

    #[test]
    fn ones_own_goes_first() {
        for name in ["Aaa", "Zzz"] {
            let source = format!(
                "name = '{name}'\nextensions = ['rs', 'JS']\nfilenames = ['Makefile']\n\
                 aliases = ['python']\nfirst-line = '^%.*'\n"
            );
            let (registry, errors) = Registry::new([("mine".to_owned(), source)]);
            assert!(errors.is_empty(), "{errors:?}");
            for (file, first_line) in [("a.rs", ""), ("b.js", ""), ("makefile", ""), ("c", "%!PS")]
            {
                let language = registry.detect(Some(Path::new(file)), first_line);
                assert_eq!(language.id, "mine", "{file}");
            }
            // Ids are what they are.
            assert_eq!(registry.id_of("python"), Some("python"));
            assert_eq!(registry.id_of("rs"), Some("mine"));
        }
    }

    #[test]
    fn no_two_languages_claim_the_same_file() {
        let registry = Registry::builtin();
        let mut claimed: FxHashMap<String, &str> = FxHashMap::default();
        for entry in &registry.entries {
            for name in &entry.file.filenames {
                if let Some(other) = claimed.insert(name.to_lowercase(), &entry.id) {
                    assert_eq!(other, entry.id, "{name}");
                }
            }
        }
    }

    #[test]
    fn a_mistake_is_told_once() {
        let own = |id: &str, source: &str| (id.to_owned(), source.to_owned());
        let wrong = "extensions = ['one']\n[[rules]]\nmatch = '('\n";
        // The last of them is right, but of no use without the others.
        let (registry, errors) = Registry::new([
            own("c-three", "extends = 'b-two'\nextensions = ['three']\n"),
            own("b-two", "extends = 'one'\nextensions = ['two']\n"),
            own("one", wrong),
        ]);
        let told: Vec<String> = errors.iter().map(ToString::to_string).collect();
        let expected = "one: Line 3: The pattern “(” is not right. Unclosed group";
        assert_eq!(told, [expected]);
        assert_eq!(registry.detect(Some(Path::new("a.three")), "").id, "text");

        // The same if it is the file that cannot be read.
        let sources = [own("two", "extends = 'one'"), own("one", "name = ")];
        let (_, errors) = Registry::new(sources);
        assert_eq!(errors.len(), 1, "{errors:?}");

        // Going round in circles is nobody's fault in particular.
        let sources = [own("one", "extends = 'two'"), own("two", "extends = 'one'")];
        let (_, errors) = Registry::new(sources);
        assert_eq!(errors.len(), 1, "{errors:?}");
        let what = &errors[0].mistake.what;
        assert!(what.starts_with("It starts from itself"), "{what}");
    }

    #[test]
    fn others_do_without_ones_own_if_they_have_to() {
        let parse = |(id, source): &(&str, &str)| {
            let file = LanguageFile::parse(id, source).unwrap();
            ((*id).to_owned(), file)
        };
        let files: Files = BUILTIN.iter().map(parse).collect();
        let others = |base: &str| -> Vec<&String> {
            let needs = |id: &&String| bases(id, &files).iter().any(|it| it == base);
            files.keys().filter(needs).collect()
        };
        // Everything that was in there is gone.
        let source = "name = 'Mine'\n[words]\nkeyword = 'mine'\n";
        for base in files.keys().filter(|id| !others(id).is_empty()) {
            let (registry, errors) = Registry::new([(base.clone(), source.to_owned())]);
            assert!(errors.is_empty(), "{base}: {errors:?}");
            assert_eq!(registry.by_name(base).unwrap().name, "Mine");
            for other in others(base) {
                assert!(registry.by_name(other).is_some(), "{other} without {base}");
            }
        }
    }

    #[test]
    fn every_language_file_is_listed() {
        let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("languages");
        let mut on_disk: Vec<String> = std::fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|e| e == "toml"))
            .map(|path| path.file_stem().unwrap().to_string_lossy().into_owned())
            .collect();
        on_disk.sort();
        let mut listed: Vec<String> = super::super::languages::BUILTIN
            .iter()
            .map(|(id, _)| (*id).to_owned())
            .collect();
        listed.sort();
        assert_eq!(listed, on_disk);
    }

    #[test]
    fn no_two_languages_claim_the_same_extension() {
        let registry = Registry::builtin();
        let mut claimed: FxHashMap<&str, &str> = FxHashMap::default();
        for entry in &registry.entries {
            for extension in &entry.file.extensions {
                if let Some(other) = claimed.insert(extension, &entry.id) {
                    panic!(".{extension} belongs to both {other} and {}", entry.id);
                }
            }
        }
    }

    #[test]
    fn files_are_recognised_by_name_then_by_their_first_line() {
        assert_eq!(detect("main.rs", ""), "rust");
        assert_eq!(detect("dir.with.dots/Makefile", ""), "make");
        assert_eq!(detect("config.JSON.bak", ""), "json");
        assert_eq!(detect("run", "#!/usr/bin/env python3"), "python");
        assert_eq!(detect("run", "#!/bin/bash -e"), "shell");
        assert_eq!(
            detect("run", "#!/usr/bin/env -S NODE=1 node --foo"),
            "javascript"
        );
        assert_eq!(detect("thing", "<?xml version=\"1.0\"?>"), "xml");
        assert_eq!(detect("thing", "# vim: set ft=ruby:"), "ruby");
        assert_eq!(detect("thing", "; -*- mode: Lisp -*-"), "lisp");
        assert_eq!(detect("notes.unknown", "hello"), "text");
    }

    #[test]
    fn a_custom_language_can_extend_the_one_it_replaces() {
        let (registry, errors) = Registry::new([(
            "rust".to_owned(),
            "extends = 'rust'\nname = 'My Rust'\n[words]\nkeyword = 'gizmo'".to_owned(),
        )]);
        assert!(errors.is_empty(), "{errors:?}");
        let rust = registry.by_name("rust").unwrap();
        assert_eq!(rust.name, "My Rust");
        assert!(rust.vocabulary.iter().any(|word| word == "gizmo"));
        assert!(rust.vocabulary.iter().any(|word| word == "struct"));
    }

    #[test]
    fn a_broken_custom_language_is_reported_and_skipped() {
        let (registry, errors) = Registry::new([
            ("broken".to_owned(), "name = ".to_owned()),
            ("loop".to_owned(), "extends = 'pool'".to_owned()),
            ("pool".to_owned(), "extends = 'loop'".to_owned()),
        ]);
        // One for the first, and one for the two that lead to each other.
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(registry.by_name("rust").is_some());
        assert!(registry.by_name("broken").is_none());
    }
}
