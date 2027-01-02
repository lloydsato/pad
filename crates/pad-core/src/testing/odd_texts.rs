//! Every part of the engine gets texts nobody would think of, and has to keep
//! what it promises about its answers.

use std::ops::Range;

use super::{Rng, odd_text};
use crate::{
    Bias, CellMetrics, LineEnding, Text, Transaction,
    chars::{WordChars, WordStop, next_word, prev_word, word_at},
    diff::{Ignore, hunks_ignoring, line_differences},
    encoding::{self, Encoding, looks_binary},
    export,
    filter::{self, Shown},
    fuzzy::fuzzy_match,
    inspect::{clean_up, findings},
    links::link_at,
    outline::path_at,
    search::{Finder, Mode, Query, Template},
    settings::Settings,
    snippets, spoken,
    stats::{Stats, Sum},
    syntax::{Highlighter, Registry, symbols},
    table,
    theme::Themes,
    transform::{self, Blanks, Case, Digest, Sort, SortKey},
    words,
};

/// Calls a check with many texts. The last one printed is the one that failed.
fn with_texts(seed: u64, count: usize, mut check: impl FnMut(&mut Rng, &str)) {
    let mut rng = Rng::new(seed);
    for _ in 0..count {
        let source = odd_text(&mut rng, 30);
        println!("{source:?}");
        check(&mut rng, &source);
    }
}

/// Some place in a text where something can start or end.
fn place(rng: &mut Rng, text: &Text) -> usize {
    text.clip(rng.below(text.len() + 1), Bias::Left)
}

/// The ranges are in order, do not touch more than their ends, and cut no
/// letter in two.
fn are_apart(source: &str, ranges: impl IntoIterator<Item = Range<usize>>) {
    let mut last = 0;
    for range in ranges {
        assert!(last <= range.start && range.start <= range.end, "{range:?}");
        assert!(source.get(range.clone()).is_some(), "{range:?}");
        last = range.end;
    }
}

#[test]
fn words_end_somewhere() {
    with_texts(1, 400, |rng, source| {
        let text = Text::from(source);
        let extra = *rng.pick(&["", "-", "é'", "\u{301}"]);
        let chars = WordChars::new(extra);
        let at = place(rng, &text);
        for stop in [WordStop::Start, WordStop::End] {
            let (before, after) = (
                prev_word(&text, at, &chars, stop),
                next_word(&text, at, &chars, stop),
            );
            assert!(before < at || at == 0 && before == 0);
            assert!(after > at || at == text.len() && after == at);
            assert_eq!(text.clip(before, Bias::Left), before);
            assert_eq!(text.clip(after, Bias::Left), after);
        }
        let word = word_at(&text, at, &chars);
        assert!(word.start <= at && at <= word.end);
        assert!(source.get(word).is_some());

        let typed = words::prefix(&text, at, &chars);
        assert!(typed.end == at && source.get(typed.clone()).is_some());
        let vocabulary = ["abc".to_owned(), "é日".to_owned()];
        for suggestion in words::suggest(&text, at, &chars, &vocabulary) {
            assert!(!suggestion.text.is_empty());
            are_apart(&suggestion.text, suggestion.ranges);
        }
    });
}

#[test]
fn every_encoding_gives_back_what_it_took() {
    let all: Vec<Encoding> = encoding::groups()
        .into_iter()
        .flat_map(|(_, list)| list)
        .collect();
    with_texts(2, 60, |rng, source| {
        for encoding in &all {
            let encoded = encoding.encode(source);
            for &(at, c) in &encoded.unmappable {
                assert_eq!(source[at..].chars().next(), Some(c));
            }
            let decoded = encoding.decode(&encoded.bytes);
            assert!(!decoded.lossy, "{encoding}");
            if encoded.unmappable.is_empty() {
                // The mark at the start says how a file is encoded and is no
                // part of the text.
                let expected = source.trim_start_matches('\u{feff}');
                let found = decoded.text.trim_start_matches('\u{feff}');
                assert_eq!(found, expected, "{encoding}");
            }
        }
        // Any bytes are text in the end.
        let mut bytes = source.as_bytes().to_vec();
        for _ in 0..rng.below(6) {
            let at = rng.below(bytes.len() + 1);
            bytes.insert(at, rng.next() as u8);
        }
        bytes.truncate(rng.below(bytes.len() * 2 + 1));
        looks_binary(&bytes);
        let found = Encoding::detect(&bytes);
        let again = found.encoding.decode(&bytes);
        assert_eq!(again.text, found.text);
        for encoding in &all {
            encoding.decode(&bytes);
        }
    });
}

fn queries() -> Vec<Finder> {
    let texts = ["a", "x", "É", "\n", "日本", "ß", "ss", "i"];
    let patterns = [
        "^|a",
        "$",
        "[ab]?$",
        "\\n",
        "\\r",
        "\\s+",
        "(a|é)?(b)?",
        ".",
        "(?<=a)|b",
        "(.)\\1",
        "\\b",
        "^$",
        "(?m)\\s*$",
        "\\R",
    ];
    let mut finders = Vec::new();
    for (mode, finds) in [(Mode::Text, &texts[..]), (Mode::Regex, &patterns[..])] {
        for find in finds {
            for options in 0..8 {
                let query = Query {
                    find: (*find).into(),
                    mode,
                    match_case: options & 1 > 0,
                    whole_word: options & 2 > 0,
                    dot_all: options & 4 > 0,
                };
                // Not everything is understood, which is fine.
                finders.extend(Finder::new(&query));
            }
        }
    }
    finders
}

#[test]
fn what_is_found_is_there() {
    let finders = queries();
    with_texts(3, 300, |rng, source| {
        let text = Text::from(source);
        let finder = rng.pick(&finders);
        println!("{:?}", finder.query());
        let (from, to) = (place(rng, &text), place(rng, &text));
        let range = from.min(to)..from.max(to);
        let Ok(found) = finder.find_all(source, range.clone(), 1000, &|| false) else {
            return;
        };
        are_apart(source, found.matches.iter().cloned());
        for hit in &found.matches {
            assert!(range.start <= hit.start && hit.end <= range.end);
        }

        let with = *rng.pick(&["", "$0", "$1x$2", "\\U$0é", "\n", "日"]);
        let ending = *rng.pick(&[LineEnding::Lf, LineEnding::CrLf]);
        let template = Template::new(with, finder.query().mode, rng.below(2) == 0, ending);
        let edits = finder
            .replace_all(source, std::slice::from_ref(&range), &template)
            .unwrap();
        are_apart(source, edits.iter().map(|edit| edit.range.clone()));
        assert!(edits.len() <= found.matches.len());
        let mut changed = text.clone();
        let (undo, _) = Transaction::new(edits).apply(&mut changed);
        undo.apply(&mut changed);
        assert_eq!(changed.to_string(), source);

        let lines = |inverted| {
            let options = filter::Options {
                context: 0,
                inverted,
            };
            filter::lines(&text, finder, options, &|| false)
        };
        let (Ok(Some(shown)), Ok(Some(others))) = (lines(false), lines(true)) else {
            return;
        };
        let count = |shown: &Shown| shown.lines.iter().map(Range::len).sum::<usize>();
        assert_eq!(count(&shown), shown.matching);
        assert_eq!(count(&shown) + count(&others), text.line_count());
        for line in shown.lines {
            assert!(!line.is_empty() && line.end <= text.line_count());
            assert!(
                others
                    .lines
                    .iter()
                    .all(|other| other.start >= line.end || other.end <= line.start)
            );
        }
    });
}

#[test]
fn names_are_matched_in_whole_letters() {
    with_texts(4, 400, |rng, source| {
        let text = Text::from(source);
        let (from, to) = (place(rng, &text), place(rng, &text));
        let part = &source[from.min(to)..from.max(to)];
        for query in [part, &odd_text(rng, 4)] {
            if let Some(found) = fuzzy_match(query, source) {
                are_apart(source, found.ranges);
            } else if query == part && source.chars().count() < 400 {
                panic!("{query:?} is a part of it");
            }
        }
    });
}

#[test]
fn what_is_cleaned_up_is_clean() {
    with_texts(5, 400, |_, source| {
        let mut text = Text::from(source);
        let found = findings(source, usize::MAX);
        are_apart(source, found.iter().map(|finding| finding.range.clone()));
        let edits = clean_up(&text, &found);
        assert_eq!(edits.len(), found.len());
        Transaction::new(edits).apply(&mut text);
        assert_eq!(findings(&text.to_string(), 10).len(), 0, "{text:?}");
    });
}

#[test]
fn places_have_an_address_or_none() {
    with_texts(6, 400, |rng, source| {
        let odd = *rng.pick(&[
            "http://",
            "https://a.b/",
            "www.",
            "mailto:é@",
            "ftp://[::1]/",
        ]);
        let mut source = source.to_owned();
        let at = place(rng, &Text::from(&*source));
        source.insert_str(at, odd);
        let text = Text::from(&*source);
        for offset in [at, place(rng, &text), place(rng, &text), text.len()] {
            if let Some(link) = link_at(&text, offset) {
                assert!(link.contains(&offset));
                assert!(source.get(link).is_some());
            }
            for language in ["json", "yaml", "xml", "toml", "ini", "text"] {
                assert_ne!(path_at(&text, offset, language).as_deref(), Some(""));
            }
        }
    });
}

#[test]
fn snippets_fit_their_text() {
    let signs = [
        "$",
        "$1",
        "${1:",
        "}",
        "$0",
        "$$",
        "${2}",
        "${",
        "$DATE",
        "$SELECTION",
        "${10:é",
        "\\$",
        "${a:b}",
        "$é",
        "${3:$4}",
    ];
    with_texts(7, 500, |rng, source| {
        let text = Text::from(source);
        let mut template = String::new();
        for _ in 0..rng.below(8) {
            let (from, to) = (place(rng, &text), place(rng, &text));
            template.push_str(rng.pick(&signs));
            template.push_str(&source[from.min(to)..from.max(to)]);
        }
        println!("{template:?}");
        let value = |name: &str| (name != "é").then(|| format!("{name}\nx"));
        let expanded = snippets::expand(&template, "  ", "\t", "\r\n", &value);
        assert!(!expanded.stops.is_empty());
        for stop in expanded.stops {
            assert!(!stop.is_empty());
            for range in stop {
                assert!(expanded.text.get(range).is_some());
            }
        }
        let _ = snippets::parse(source);
    });
}

#[test]
fn every_letter_is_told() {
    with_texts(8, 400, |rng, source| {
        let text = Text::from(source);
        let chars = WordChars::default();
        let line = rng.below(text.line_count());
        let pieces = spoken::pieces(&text, text.line_range_with_ending(line), &chars);
        let whole = text.line_range_with_ending(line);
        let (first, last) = (pieces.first().unwrap(), pieces.last().unwrap());
        assert!(first.range.start == whole.start && last.range.end == whole.end);
        for (index, piece) in pieces.iter().enumerate() {
            assert!(index == 0 || pieces[index - 1].range.end == piece.range.start);
            let letters: usize = piece.letters.iter().map(|&size| usize::from(size)).sum();
            assert_eq!(letters, piece.range.len());
            assert!(
                piece
                    .words
                    .iter()
                    .all(|&word| usize::from(word) < piece.letters.len())
            );
            for letter in 0..piece.letters.len() {
                let offset = piece.offset_of(letter);
                assert!(text.is_char_boundary(offset));
                assert_eq!(spoken::place(&pieces, offset), (index, letter));
            }
        }
    });
}

#[test]
fn counting_in_parts_is_the_same() {
    with_texts(9, 400, |rng, source| {
        let text = Text::from(source);
        let lines = || (0..text.line_count()).map(|line| text.line_range_with_ending(line));
        let whole = Stats::of([source]);
        // A lone \r ends a line for the one and not for the other.
        if !source.replace("\r\n", "").contains('\r') {
            assert_eq!(Stats::of(lines().map(|line| &source[line])), whole);
            assert_eq!(whole.lines, text.line_count());
        }
        assert!(whole.letters <= whole.characters && whole.characters <= whole.bytes);
        Sum::of(lines().map(|line| &source[line]));
        let number = f64::from_bits(rng.next());
        assert!(!crate::stats::readable(number).is_empty());
    });
}

#[test]
fn tables_are_cut_between_letters() {
    with_texts(10, 400, |rng, source| {
        let text = Text::from(source);
        let at = place(rng, &text);
        let delimiter = table::delimiter(&text).unwrap_or(',');
        for line in text.lines() {
            are_apart(&line, table::cells(&line, delimiter));
        }
        let columns = table::columns(&text, delimiter, &CellMetrics);
        assert!(columns.starts.is_sorted());
        let (column, _) = table::column_at(&text, at, delimiter);
        assert!(column <= columns.starts.len());
    });
}

#[test]
fn every_language_reads_any_text() {
    let registry = Registry::builtin();
    let languages: Vec<String> = registry.list().map(|(id, _)| id.to_owned()).collect();
    let mut rng = Rng::new(11);
    for id in &languages {
        let language = registry.by_name(id).unwrap();
        let source = odd_text(&mut rng, 60);
        println!("{id}: {source:?}");
        let text = Text::from(&*source);
        let mut highlighter = Highlighter::new(registry.clone(), language.clone(), &text);
        highlighter.advance(&text, text.last_line(), usize::MAX);
        for line in 0..text.line_count() {
            let content = text.line(line);
            let tokens = highlighter.tokens(&text, line);
            are_apart(
                &content,
                tokens
                    .iter()
                    .map(|token| token.start as usize..token.end as usize),
            );
            if let Some(fold) = highlighter.fold_at(&text, line) {
                assert!(fold.first == line && fold.last > line);
                assert!(fold.last < text.line_count());
            }
        }
        for fold in highlighter.folds(&text) {
            assert!(fold.first < fold.last && fold.last < text.line_count());
        }
        for _ in 0..5 {
            let (from, to) = (place(&mut rng, &text), place(&mut rng, &text));
            highlighter.matching_bracket(&text, from);
            highlighter.style_when_typed(&text, from);
            let range = from.min(to)..from.max(to);
            if let Some(pair) = highlighter.enclosing_brackets(&text, range.clone()) {
                assert!(pair.open < range.start.max(1) && pair.close >= range.end);
            }
        }
        for symbol in symbols(&registry, &language, &text, || false) {
            assert!(!symbol.name.is_empty());
        }
    }
}

#[test]
fn pages_say_what_the_text_says() {
    let (registry, themes) = (Registry::builtin(), Themes::default());
    with_texts(12, 60, |rng, source| {
        let text = Text::from(source);
        let language = *rng.pick(&["rust", "html", "markdown", "python", "text"]);
        let options = export::Options {
            title: source,
            tab_size: 4,
            line_numbers: rng.below(2) == 0,
            print: false,
        };
        let language = registry.by_name(language).unwrap();
        let theme = themes.get("", rng.below(2) == 0);
        let page = export::html(&registry, &language, &text, theme, &options);
        let content = page.split_once("<pre>").unwrap().1;
        let content = content.rsplit_once("</pre>").unwrap().0;
        assert_eq!(content.matches("class=\"l\"").count(), text.line_count());
        // Without the tags, it is the text again.
        let mut plain = String::new();
        for part in content.split('<') {
            plain.push_str(part.split_once('>').map_or("", |(_, rest)| rest));
        }
        for (sign, c) in [
            ("&lt;", "<"),
            ("&gt;", ">"),
            ("&quot;", "\""),
            ("&amp;", "&"),
        ] {
            plain = plain.replace(sign, c);
        }
        let lines: String = text.lines().collect();
        assert_eq!(plain.replace(['\n', '\r'], ""), lines);
    });
}

#[test]
fn lines_can_be_tidied_twice() {
    with_texts(13, 400, |rng, source| {
        let text = Text::from(source);
        let owned: Vec<String> = text.lines().map(|line| line.into_owned()).collect();
        let lines: Vec<&str> = owned.iter().map(String::as_str).collect();
        for &line in &lines {
            for blanks in [
                Blanks::Trailing,
                Blanks::Leading,
                Blanks::Both,
                Blanks::Inner,
            ] {
                let once = transform::remove_blanks(line, blanks).into_owned();
                assert_eq!(transform::remove_blanks(&once, blanks), once);
            }
            let (to_tabs, leading) = (rng.below(2) == 0, rng.below(2) == 0);
            let width = 1 + rng.below(8);
            let once = transform::convert_indent(line, width, to_tabs, leading).into_owned();
            assert_eq!(
                transform::convert_indent(&once, width, to_tabs, leading),
                once
            );
            let letters = |text: &str| text.split_whitespace().collect::<String>();
            let wrapped = transform::wrap_lines(line, rng.below(12));
            assert!(!wrapped.is_empty());
            assert_eq!(letters(&wrapped.concat()), letters(line));
        }
        let mut sorted = lines.clone();
        let keys = [
            SortKey::Exact,
            SortKey::Natural,
            SortKey::Number,
            SortKey::Length,
        ];
        for key in keys {
            let descending = rng.below(2) == 0;
            transform::sort_lines(&mut sorted, Sort { key, descending }, |line| line);
            let once = sorted.clone();
            transform::sort_lines(&mut sorted, Sort { key, descending }, |line| line);
            assert_eq!(sorted, once);
        }
        sorted.sort();
        let mut all = lines.clone();
        all.sort();
        assert_eq!(sorted, all);
        let unique = transform::unique_lines(&lines, false, false);
        all.dedup();
        assert_eq!(unique.len(), all.len());
        transform::unique_lines(&lines, true, true);
    });
}

#[test]
fn changing_back_and_forth() {
    use transform::{Convert as C, convert};
    with_texts(14, 400, |rng, source| {
        for case in Case::ALL {
            transform::change_case(source, case);
        }
        for digest in Digest::ALL {
            assert!(!transform::digest(source.as_bytes(), digest).is_empty());
        }
        for (there, back) in [
            (C::Base64Encode, C::Base64Decode),
            (C::UrlEncode, C::UrlDecode),
            (C::HexEncode, C::HexDecode),
            (C::HtmlEncode, C::HtmlDecode),
            (C::JsonEscape, C::JsonUnescape),
        ] {
            // Also what nobody encoded before.
            let _ = convert(source, back, "  ");
            let encoded = convert(source, there, "  ").unwrap();
            if !source.is_empty() {
                assert_eq!(convert(&encoded, back, "  ").as_deref(), Ok(source));
            }
        }
        let small = odd_text(rng, 5);
        for (format, minify) in [(C::JsonFormat, C::JsonMinify), (C::XmlFormat, C::XmlMinify)] {
            for source in [source, &small] {
                let Ok(once) = convert(source, format, "  ") else {
                    continue;
                };
                assert_eq!(convert(&once, format, "  ").as_ref(), Ok(&once));
                assert_eq!(convert(&once, minify, ""), convert(source, minify, ""));
            }
        }
        for change in [C::UnicodeCompose, C::UnicodeDecompose] {
            let once = convert(source, change, "").unwrap();
            assert_eq!(convert(&once, change, "").as_ref(), Ok(&once));
        }
    });
}

#[test]
fn differences_are_between_letters() {
    with_texts(15, 300, |rng, source| {
        let other = match rng.below(3) {
            0 => odd_text(rng, 30),
            _ => {
                let text = Text::from(source);
                let (from, to) = (place(rng, &text), place(rng, &text));
                let mut other = source.to_owned();
                other.replace_range(from.min(to)..from.max(to), &odd_text(rng, 4));
                other
            }
        };
        let (base, current) = (Text::from(source), Text::from(&*other));
        let ignore = Ignore {
            blanks: rng.below(2) == 0,
            case: rng.below(2) == 0,
            ..Ignore::default()
        };
        let mut before = (0, 0);
        for hunk in hunks_ignoring(&base, &current, ignore) {
            assert!(hunk.base.start >= before.0 && hunk.current.start >= before.1);
            assert!(hunk.base.end <= base.line_count());
            assert!(hunk.current.end <= current.line_count());
            assert!(!hunk.base.is_empty() || !hunk.current.is_empty());
            before = (hunk.base.end, hunk.current.end);
        }
        let (old, new) = (base.line(0), current.line(0));
        let (left, right) = line_differences(&old, &new);
        are_apart(&old, left);
        are_apart(&new, right);
    });
}

#[test]
fn files_of_ones_own_may_be_broken() {
    let registry = Registry::builtin();
    let keys = [
        "theme",
        "font-size",
        "tab-size",
        "wrap",
        "[languages.rust]\n",
        "[shortcuts]\n",
        "save",
        "rulers",
        "x",
        "[colors]\n",
        "name",
        "text",
        "[[rules]]\n",
    ];
    let values = [
        " = 1\n",
        " = \"a\"\n",
        " = [1, \"b\"]\n",
        " = true\n",
        " = {}\n",
        " = -1e400\n",
        " =\n",
        " = 99999999999\n",
        " = \"é\n",
    ];
    with_texts(16, 400, |rng, source| {
        let mut written = String::new();
        for _ in 0..rng.below(6) {
            written.push_str(rng.pick(&keys));
            written.push_str(rng.pick(&values));
        }
        for source in [source, &*written, &format!("{written}{source}")] {
            let (settings, problems) = Settings::parse(source);
            let saved = settings.write_over(source);
            let (again, left) = Settings::parse(&saved);
            assert_eq!(again, settings, "{saved:?}");
            // What nobody knows stays, as it may be from a later version.
            assert!(left.iter().all(|problem| problems.contains(problem)));
            let _ = Themes::default().add(source);
            let _ = Registry::new([("x".to_owned(), source.to_owned())]);
            let _ = snippets::parse(source);
        }
        let first = source.lines().next().unwrap_or_default();
        let path = std::path::Path::new(first);
        registry.detect(Some(path), first);
    });
}
