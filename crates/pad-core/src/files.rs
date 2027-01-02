//! Searching through folders.

use std::{
    ops::Range,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use ignore::{
    WalkBuilder, WalkState,
    overrides::{Override, OverrideBuilder},
};
use serde::{Deserialize, Serialize};

use crate::{
    Text,
    encoding::{Encoding, looks_binary},
    search::{Finder, Template},
    storage::{self, Known, Versions},
};

/// Where to look.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Scope {
    pub folders: Vec<PathBuf>,
    /// File names to look in, such as `*.rs, src/**`. Everything if empty. An
    /// exclamation mark leaves files out.
    pub files: String,
    /// Skips what `.gitignore` says to, and the folders of version control.
    pub skip_ignored: bool,
    pub include_hidden: bool,
}

impl Default for Scope {
    fn default() -> Self {
        Self {
            folders: Vec::new(),
            files: String::new(),
            skip_ignored: true,
            include_hidden: false,
        }
    }
}

/// Files larger than this are skipped.
const SIZE_LIMIT: u64 = 256 << 20;
/// No result list is useful beyond this.
const MATCH_LIMIT: usize = 100_000;
/// How much of a long line to show.
const PREVIEW: usize = 240;

/// Every match in one file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileMatches {
    pub path: PathBuf,
    pub lines: Vec<MatchingLine>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MatchingLine {
    pub line: usize,
    /// Where the first match starts in the file, and its length.
    pub offset: usize,
    pub length: usize,
    /// The line, cut down to what is around the matches if it is long.
    pub text: String,
    /// Where the matches are in `text`.
    pub ranges: Vec<Range<usize>>,
}

/// How a search went.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub files_searched: usize,
    pub files_matched: usize,
    pub matches: usize,
    /// There were more than anyone could look at.
    pub is_partial: bool,
    /// Why some of it could not be searched.
    pub problem: Option<String>,
}

impl Scope {
    /// Goes through every file, on several threads at once.
    fn walk(&self, cancelled: &AtomicBool, visit: &(dyn Fn(&Path) + Sync)) -> Result<(), String> {
        let mut folders = self.folders.iter();
        let Some(first) = folders.next() else {
            return Ok(());
        };
        let mut walk = WalkBuilder::new(first);
        folders.for_each(|folder| {
            walk.add(folder);
        });
        walk.overrides(self.patterns(first)?)
            .hidden(!self.include_hidden)
            .git_ignore(self.skip_ignored)
            .git_global(self.skip_ignored)
            .git_exclude(self.skip_ignored)
            .ignore(self.skip_ignored)
            .require_git(false)
            .max_filesize(Some(SIZE_LIMIT))
            .filter_entry(|entry| {
                !matches!(
                    entry.file_name().to_str(),
                    Some(".git" | ".hg" | ".svn" | ".jj")
                )
            });
        walk.build_parallel().run(|| {
            Box::new(|entry| {
                if cancelled.load(Ordering::Relaxed) {
                    return WalkState::Quit;
                }
                if let Ok(entry) = entry
                    && entry.file_type().is_some_and(|kind| kind.is_file())
                {
                    visit(entry.path());
                }
                WalkState::Continue
            })
        });
        Ok(())
    }

    /// Whether a document that is open is one of the files to look in, going
    /// by its name.
    pub fn includes(&self, path: &Path) -> Result<bool, String> {
        let root = self.folders.iter().find(|folder| path.starts_with(folder));
        let root = root.map(PathBuf::as_path).or(path.parent());
        let patterns = self.patterns(root.unwrap_or(Path::new("")))?;
        Ok(!patterns.matched(path, false).is_ignore())
    }

    /// What is typed as the files to look in.
    fn patterns(&self, root: &Path) -> Result<Override, String> {
        let mut patterns = OverrideBuilder::new(root);
        for pattern in self.files.split([',', ';']).map(str::trim) {
            if !pattern.is_empty() {
                patterns
                    .add(pattern)
                    .map_err(|_| format!("“{pattern}” is not a file name pattern"))?;
            }
        }
        patterns.build().map_err(|error| error.to_string())
    }

    /// Lists files, for opening one by name.
    pub fn list(&self, cancelled: &AtomicBool, limit: usize) -> Vec<PathBuf> {
        let files = Mutex::new(Vec::new());
        let full = AtomicBool::new(false);
        let _ = self.walk(cancelled, &|path| {
            if full.load(Ordering::Relaxed) {
                return;
            }
            let mut files = files.lock().unwrap();
            if files.len() < limit {
                files.push(path.to_owned());
            } else {
                full.store(true, Ordering::Relaxed);
            }
        });
        let mut files = files.into_inner().unwrap();
        files.sort();
        files
    }
}

/// Searches files and reports each one that matches as soon as it is done.
/// `open` gives the text of files that are open and may have unsaved changes.
pub fn search(
    scope: &Scope,
    finder: &Finder,
    cancelled: &AtomicBool,
    open: &(dyn Fn(&Path) -> Option<String> + Sync),
    found: &(dyn Fn(FileMatches) + Sync),
) -> Summary {
    let (searched, matched, matches) = (
        AtomicUsize::new(0),
        AtomicUsize::new(0),
        AtomicUsize::new(0),
    );
    let problem = Mutex::new(None);
    let result = scope.walk(cancelled, &|path| {
        let total = matches.load(Ordering::Relaxed);
        if total >= MATCH_LIMIT {
            return;
        }
        let text = match open(path) {
            Some(text) => text,
            None => match std::fs::read(path) {
                Ok(bytes) if looks_binary(&bytes) => return,
                Ok(bytes) => Encoding::detect(&bytes).text,
                Err(_) => return,
            },
        };
        searched.fetch_add(1, Ordering::Relaxed);
        let whole = [0..text.len()];
        match search_text(finder, &text, &whole, MATCH_LIMIT - total, cancelled) {
            Ok(lines) if lines.is_empty() => {}
            Ok(lines) => {
                let count: usize = lines.iter().map(|line| line.ranges.len()).sum();
                matches.fetch_add(count, Ordering::Relaxed);
                matched.fetch_add(1, Ordering::Relaxed);
                found(FileMatches {
                    path: path.to_owned(),
                    lines,
                });
            }
            Err(message) => {
                problem.lock().unwrap().get_or_insert(message);
            }
        }
    });
    let matches = matches.into_inner();
    Summary {
        files_searched: searched.into_inner(),
        files_matched: matched.into_inner(),
        matches,
        is_partial: matches >= MATCH_LIMIT,
        problem: result.err().or(problem.into_inner().unwrap()),
    }
}

/// Searches texts that are open, or only some `parts` of them. Gives the lines
/// that match for each of them.
pub fn search_texts(
    texts: &[Text],
    parts: Option<&[Range<usize>]>,
    finder: &Finder,
    cancelled: &AtomicBool,
) -> (Vec<Vec<MatchingLine>>, Summary) {
    let mut summary = Summary::default();
    let mut look = |text: &Text| {
        let room = MATCH_LIMIT - summary.matches;
        if room == 0 || cancelled.load(Ordering::Relaxed) {
            return Vec::new();
        }
        summary.files_searched += 1;
        let whole = [0..text.len()];
        let parts = parts.unwrap_or(&whole);
        let found = search_text(finder, &text.to_string(), parts, room, cancelled);
        let lines = found.unwrap_or_else(|message| {
            summary.problem.get_or_insert(message);
            Vec::new()
        });
        summary.files_matched += usize::from(!lines.is_empty());
        let counts = lines.iter().map(|line| line.ranges.len());
        summary.matches += counts.sum::<usize>();
        lines
    };
    let lines = texts.iter().map(&mut look).collect();
    summary.is_partial = summary.matches >= MATCH_LIMIT;
    (lines, summary)
}

/// The lines of one text that match.
fn search_text(
    finder: &Finder,
    text: &str,
    parts: &[Range<usize>],
    limit: usize,
    cancelled: &AtomicBool,
) -> Result<Vec<MatchingLine>, String> {
    let is_cancelled = || cancelled.load(Ordering::Relaxed);
    let found = finder.find_within(text, parts, limit, &is_cancelled)?;
    let mut lines: Vec<MatchingLine> = Vec::new();
    let bytes = text.as_bytes();
    // Counts line endings from one match to the next.
    let (mut line, mut line_start, mut counted) = (0, 0, 0);
    for hit in found.matches {
        let breaks = memchr::memchr2_iter(b'\n', b'\r', &bytes[counted..hit.start]);
        for at in breaks.map(|at| at + counted) {
            if bytes[at] == b'\r' && bytes.get(at + 1) == Some(&b'\n') {
                continue;
            }
            line += 1;
            line_start = at + 1;
        }
        counted = hit.start.max(counted);
        let line_end = memchr::memchr2(b'\n', b'\r', &bytes[line_start..])
            .map_or(text.len(), |at| line_start + at);
        let shown = hit.start.min(line_end)..hit.end.min(line_end);

        if let Some(last) = lines.last_mut().filter(|last| last.line == line) {
            // On the same line: part of the same result, if it is in view.
            let offset = last.offset - last.ranges[0].start;
            if shown.end <= offset + last.text.len() && shown.start >= offset {
                last.ranges.push(shown.start - offset..shown.end - offset);
            } else {
                let end = last.text.len();
                last.ranges.push(end..end);
            }
            continue;
        }
        let whole = &text[line_start..line_end];
        let indent = whole.len() - whole.trim_start().len();
        let (from, to) = if whole.len() - indent <= PREVIEW {
            ((line_start + indent).min(shown.start), line_end)
        } else {
            let from = (line_start + indent)
                .max(shown.start.saturating_sub(PREVIEW / 4))
                .min(shown.start);
            (from, (from + PREVIEW).max(shown.end).min(line_end))
        };
        let (from, to) = (text.floor_char_boundary(from), text.ceil_char_boundary(to));
        lines.push(MatchingLine {
            line,
            offset: hit.start,
            length: hit.len(),
            text: text[from..to].to_owned(),
            ranges: vec![shown.start - from..shown.end - from],
        });
    }
    Ok(lines)
}

/// Replaces every match in a file on disk, keeping its encoding and line
/// endings. Returns how many there were.
///
/// With `versions`, how the file was is kept among them. It is left alone if
/// that does not work, because there would be no way back.
pub fn replace_in_file(
    path: &Path,
    finder: &Finder,
    with: &str,
    versions: Option<&Versions>,
) -> Result<usize, String> {
    use crate::{change::Transaction, document::Document};
    let loaded = storage::load(path, None).map_err(|error| storage::explain(&error))?;
    if loaded.is_binary || loaded.has_errors {
        return Err("This does not look like text".to_owned());
    }
    let known = Known {
        stamp: loaded.stamp,
        text: loaded.text.clone(),
    };
    let mut text = loaded.text;
    let line_ending = text.line_endings().dominant().unwrap_or_default();
    let template = Template::new(with, finder.query().mode, false, line_ending);
    let content = text.to_string();
    let edits = finder.replace_all(&content, &[0..content.len()], &template)?;
    let count = edits.len();
    if count == 0 {
        return Ok(0);
    }
    Transaction::new(edits).apply(&mut text);
    let mut document = Document::plain(text);
    document.opened_as(loaded.encoding);
    if let Some(versions) = versions {
        versions.keep(path).map_err(|error| {
            let problem = storage::explain(&error);
            format!("An older version of it could not be kept. {problem}")
        })?;
    }
    known
        .check(path, loaded.encoding)
        .and_then(|()| storage::save_over(path, &document.save_point()))
        .map_err(|error| error.to_string())?;
    Ok(count)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::search::Query;

    fn folder() -> tempfile::TempDir {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        fs::create_dir_all(root.join("src/deep")).unwrap();
        fs::create_dir_all(root.join("target")).unwrap();
        fs::write(root.join(".gitignore"), "target\n").unwrap();
        fs::write(
            root.join("src/a.rs"),
            "fn needle() {}\r\n\r\n  needle(needle)\r\n",
        )
        .unwrap();
        fs::write(root.join("src/deep/b.txt"), "no\nneedle").unwrap();
        fs::write(root.join("target/c.rs"), "needle").unwrap();
        fs::write(root.join("src/d.bin"), b"needle\0\x01\x02").unwrap();
        fs::write(root.join("src/latin.txt"), b"caf\xe9 needle").unwrap();
        folder
    }

    fn run(scope: &Scope) -> (Vec<FileMatches>, Summary) {
        let finder = Finder::new(&Query::text("needle")).unwrap();
        let found = Mutex::new(Vec::new());
        let summary = search(
            scope,
            &finder,
            &AtomicBool::new(false),
            &|_| None,
            &|file| {
                found.lock().unwrap().push(file);
            },
        );
        let mut found = found.into_inner().unwrap();
        found.sort_by(|a, b| a.path.cmp(&b.path));
        (found, summary)
    }

    #[test]
    fn open_documents_go_by_their_names() {
        let scope = |files: &str| Scope {
            folders: vec![PathBuf::from("/work/app")],
            files: files.to_owned(),
            ..Scope::default()
        };
        let includes = |files: &str, path: &str| scope(files).includes(Path::new(path)).unwrap();
        for path in ["/work/app/src/a.rs", "/elsewhere/a.rs", "Untitled"] {
            assert!(includes("", path));
            assert!(includes("!*.txt", path));
            assert!(!includes("*.txt", path));
        }
        assert!(includes("*.txt, *.rs", "/work/app/src/a.rs"));
        assert!(includes("*.rs", "/elsewhere/a.rs"));
        // Folders count from the one that is open.
        assert!(includes("src/**", "/work/app/src/deep/a.rs"));
        assert!(!includes("src/**", "/work/app/docs/a.rs"));
        assert!(!includes("!*.rs", "/elsewhere/a.rs"));
        assert!(scope("[").includes(Path::new("a")).is_err());
    }

    #[test]
    fn finds_what_is_there_and_skips_what_is_ignored() {
        let folder = folder();
        let mut scope = Scope {
            folders: vec![folder.path().to_owned()],
            ..Scope::default()
        };
        let (found, summary) = run(&scope);
        let names = found
            .iter()
            .map(|file| file.path.strip_prefix(folder.path()).unwrap());
        let expected = ["src/a.rs", "src/deep/b.txt", "src/latin.txt"];
        assert_eq!(names.collect::<Vec<_>>(), expected.map(Path::new));
        assert_eq!((summary.files_matched, summary.matches), (3, 5));
        let lines = &found[0].lines;
        assert_eq!((lines[0].line, lines[1].line), (0, 2));
        assert_eq!(lines[1].text, "needle(needle)");
        assert_eq!(lines[1].ranges, [0..6, 7..13]);
        assert_eq!(lines[1].offset, 20);

        scope.files = "*.rs".into();
        scope.skip_ignored = false;
        assert_eq!(run(&scope).1.files_matched, 2);
        scope.files = "!*.rs, !*.txt".into();
        assert_eq!(run(&scope).1.files_matched, 0);
        scope.files = "a[".into();
        assert!(run(&scope).1.problem.unwrap().contains("a["));
    }

    #[test]
    fn unsaved_text_counts_instead_of_the_file() {
        let folder = folder();
        let scope = Scope {
            folders: vec![folder.path().join("src/deep")],
            ..Scope::default()
        };
        let finder = Finder::new(&Query::text("needle")).unwrap();
        let summary = search(
            &scope,
            &finder,
            &AtomicBool::new(false),
            &|_| Some("needle needle".into()),
            &|_| {},
        );
        assert_eq!(summary.matches, 2);
    }

    #[test]
    fn long_lines_are_cut_down_to_the_match() {
        let finder = Finder::new(&Query::text("needle")).unwrap();
        let text = format!("{}needle{}needle", "é".repeat(400), "x".repeat(900));
        let whole = [0..text.len()];
        let found = search_text(&finder, &text, &whole, 100, &AtomicBool::new(false));
        let lines = found.unwrap();
        assert_eq!(lines.len(), 1);
        assert!(lines[0].text.len() < 300);
        assert_eq!(&lines[0].text[lines[0].ranges[0].clone()], "needle");
        assert_eq!(lines[0].ranges.len(), 2);
    }

    #[test]
    fn replacing_keeps_the_encoding_and_line_endings() {
        let folder = folder();
        let finder = Finder::new(&Query::regex(r"(\w+)\(needle\)")).unwrap();
        let path = folder.path().join("src/a.rs");
        assert_eq!(replace_in_file(&path, &finder, "x\\n$1", None), Ok(1));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "fn needle() {}\r\n\r\n  x\r\nneedle\r\n"
        );
        let finder = Finder::new(&Query::text("needle")).unwrap();
        let latin = folder.path().join("src/latin.txt");
        replace_in_file(&latin, &finder, "é", None).unwrap();
        assert_eq!(fs::read(&latin).unwrap(), b"caf\xe9 \xe9");
    }

    #[test]
    fn nothing_is_replaced_without_a_way_back() {
        let folder = folder();
        let path = folder.path().join("src/deep/b.txt");
        let finder = Finder::new(&Query::text("needle")).unwrap();
        let replace = |versions: &Versions| replace_in_file(&path, &finder, "pin", Some(versions));
        // There is a file where the folder for the versions would be.
        let blocked = Versions::new(folder.path().join("src/a.rs/versions"));
        let problem = replace(&blocked).unwrap_err();
        assert!(problem.starts_with("An older version"), "{problem}");
        assert_eq!(fs::read_to_string(&path).unwrap(), "no\nneedle");

        let versions = Versions::new(folder.path().join("versions"));
        assert_eq!(replace(&versions), Ok(1));
        assert_eq!(fs::read_to_string(&path).unwrap(), "no\npin");
        let kept = versions.list(&path);
        assert_eq!(kept.len(), 1);
        assert_eq!(fs::read_to_string(&kept[0].path).unwrap(), "no\nneedle");
    }

    #[test]
    fn texts_are_searched_one_after_the_other() {
        let texts = ["needle", "nothing", "a needle\na needle and a needle"].map(Text::from);
        let finder = Finder::new(&Query::text("needle")).unwrap();
        let (lines, summary) = search_texts(&texts, None, &finder, &AtomicBool::new(false));
        let counts: Vec<usize> = lines.iter().map(Vec::len).collect();
        assert_eq!(counts, [1, 0, 2]);
        assert_eq!(
            (summary.files_searched, summary.files_matched),
            (3, 2),
            "{summary:?}"
        );
        assert_eq!((summary.matches, summary.is_partial), (4, false));
        // Not one after it was stopped.
        let (lines, summary) = search_texts(&texts, None, &finder, &AtomicBool::new(true));
        assert_eq!((lines.len(), summary.files_searched), (3, 0));
        // Only what was asked for.
        let (text, parts) = (&texts[2..], [2..8, 9..19, 23..28]);
        let (lines, summary) = search_texts(text, Some(&parts), &finder, &AtomicBool::new(false));
        let places: Vec<_> = lines[0].iter().map(|it| (it.line, it.offset)).collect();
        assert_eq!((places, summary.matches), (vec![(0, 2), (1, 11)], 2));

        let many = Text::from("x ".repeat(MATCH_LIMIT + 5));
        let finder = Finder::new(&Query::text("x")).unwrap();
        let many = [many.clone(), many];
        let (_, summary) = search_texts(&many, None, &finder, &AtomicBool::new(false));
        assert_eq!((summary.matches, summary.is_partial), (MATCH_LIMIT, true));
        assert_eq!(summary.files_searched, 1);
    }

    #[test]
    fn files_can_be_listed() {
        let folder = folder();
        let scope = Scope {
            folders: vec![folder.path().to_owned()],
            ..Scope::default()
        };
        assert_eq!(scope.list(&AtomicBool::new(false), 100).len(), 4);
        assert_eq!(scope.list(&AtomicBool::new(false), 2).len(), 2);
    }
}
