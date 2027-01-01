//! The languages Pad knows, and working out which one a file is written in.

use std::{
    path::Path,
    sync::{Arc, OnceLock},
};

use regex::bytes::Regex;
use rustc_hash::FxHashMap;

use super::{Language, LanguageError, LanguageFile};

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
    /// Only the languages that come with Pad.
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
    /// A definition that does not parse is reported and left out.
    pub fn new(custom: impl IntoIterator<Item = (String, String)>) -> (Self, Vec<LanguageError>) {
        let mut errors = Vec::new();
        let mut files: Vec<(String, LanguageFile)> = Vec::new();
        for (id, source) in super::languages::BUILTIN {
            match LanguageFile::parse(id, source) {
                Ok(file) => files.push(((*id).to_owned(), file)),
                Err(error) => errors.push(error),
            }
        }
        let builtin = files.clone();
        for (id, source) in custom {
            match LanguageFile::parse(&id, &source) {
                Ok(file) => match files.iter_mut().find(|(known, _)| *known == id) {
                    Some((_, known)) => *known = file,
                    None => files.push((id, file)),
                },
                Err(error) => errors.push(error),
            }
        }

        let mut registry = Self {
            entries: Vec::new(),
            names: FxHashMap::default(),
            extensions: FxHashMap::default(),
            filenames: FxHashMap::default(),
            first_lines: Vec::new(),
        };
        for (id, file) in &files {
            match resolve(id, file.clone(), &files, &builtin, 0) {
                Ok(file) => registry.add(id.clone(), file, &mut errors),
                Err(error) => errors.push(error),
            }
        }
        registry
            .entries
            .sort_by_cached_key(|entry| entry.name.to_lowercase());
        registry.index();
        (registry, errors)
    }

    fn add(&mut self, id: String, file: LanguageFile, errors: &mut Vec<LanguageError>) {
        if let Some(pattern) = &file.first_line
            && let Err(error) = Regex::new(pattern)
        {
            errors.push(LanguageError {
                language: id.clone(),
                message: error.to_string(),
            });
        }
        self.entries.push(Entry {
            id,
            name: file.name.clone(),
            hidden: file.hidden,
            file,
            compiled: OnceLock::new(),
        });
    }

    fn index(&mut self) {
        for (index, entry) in self.entries.iter().enumerate() {
            self.names.insert(entry.id.clone(), index);
            for filename in &entry.file.filenames {
                self.filenames.insert(filename.to_lowercase(), index);
            }
            for extension in &entry.file.extensions {
                self.extensions.insert(extension.to_lowercase(), index);
            }
            if let Some(pattern) = &entry.file.first_line
                && let Ok(pattern) = Regex::new(pattern)
            {
                self.first_lines.push((pattern, index));
            }
        }
        for (index, entry) in self.entries.iter().enumerate() {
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
        let lower = name.to_lowercase();
        if matches!(&*lower, "text" | "plain" | "plain text" | "txt") {
            return Some(Language::plain());
        }
        let index = match self.names.get(name) {
            Some(&index) => index,
            None => *self.names.get(&lower)?,
        };
        self.compile(index).ok()
    }

    fn compile(&self, index: usize) -> Result<Arc<Language>, &LanguageError> {
        let entry = &self.entries[index];
        entry
            .compiled
            .get_or_init(|| Language::compile(&entry.id, entry.file.clone()).map(Arc::new))
            .as_ref()
            .cloned()
    }

    /// Compiles a language now and says what is wrong with it, if anything.
    pub fn check(&self, id: &str) -> Result<Arc<Language>, String> {
        let index = self
            .names
            .get(id)
            .ok_or_else(|| format!("there is no language called {id:?}"))?;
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

fn resolve(
    id: &str,
    file: LanguageFile,
    files: &[(String, LanguageFile)],
    builtin: &[(String, LanguageFile)],
    depth: usize,
) -> Result<LanguageFile, LanguageError> {
    let Some(base) = file.extends.clone() else {
        return Ok(file);
    };
    let fail = |message: String| LanguageError {
        language: id.to_owned(),
        message,
    };
    if depth > 8 {
        return Err(fail(format!("extends itself by way of {base:?}")));
    }
    // A file called rust.toml that extends rust means the built-in one.
    let pool = if base == id { builtin } else { files };
    let found = pool
        .iter()
        .find(|(known, _)| *known == base)
        .ok_or_else(|| fail(format!("extends {base:?}, which does not exist")))?;
    let base = resolve(&base, found.1.clone(), files, builtin, depth + 1)?;
    Ok(file.over(base))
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
        assert_eq!(errors.len(), 3);
        assert!(registry.by_name("rust").is_some());
        assert!(registry.by_name("broken").is_none());
    }
}
