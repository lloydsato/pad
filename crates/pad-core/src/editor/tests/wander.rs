//! Any command with any parameters, in any order: nothing may panic, every
//! caret stays where one can be, and undoing everything leads back to the start.

use super::*;
use crate::{
    command::{LineAction, Motion as M},
    search::Mode,
    transform::Digest,
};

/// What texts are made of here. Much of it is what code tends to forget.
const PIECES: &[&str] = &[
    "fn a() {\n",
    "}\n",
    "    b\n",
    "x",
    "a, b",
    " ",
    "\t",
    "(",
    "]",
    "\"",
    "'",
    "\r\n",
    "\r",
    "\n",
    "日本",
    "é",
    "e\u{301}",
    "👨‍👩‍👧",
    "\u{a0}",
    "\u{3000}",
    "/*/",
    "<!-->",
    "\u{200b}",
    "\u{2028}",
    "\u{feff}",
    "ß",
    "ﬁ",
    "İ",
    "عرب",
    "// c\n",
    "/* d",
    "*/",
    "# e\n",
    "- f\n",
    "1. g\n",
    "- [ ] h\n",
    "<p class=\"i\">",
    "</p>",
    "{\"k\": [1, 2]}",
    "if l:\n",
    "else:\n",
    "12",
    "-3.5",
    "0xff",
];

const LANGUAGES: &[&str] = &[
    "rust", "python", "markdown", "html", "css", "json", "yaml", "c", "text", "lua", "shell",
];

fn motion(rng: &mut Rng) -> M {
    let pen = (rng.below(2) == 0).then(|| rng.below(7) as u8);
    let line = *rng.pick(&[0, 1, 3, usize::MAX]);
    *rng.pick(&[
        M::Left,
        M::Right,
        M::Up,
        M::Down,
        M::WordLeft,
        M::WordRight,
        M::SubwordLeft,
        M::SubwordRight,
        M::RowStart,
        M::RowEnd,
        M::LineStart,
        M::LineEnd,
        M::ParagraphUp,
        M::ParagraphDown,
        M::PageUp,
        M::PageDown,
        M::DocumentStart,
        M::DocumentEnd,
        M::MatchingBracket,
        M::NextBookmark,
        M::PreviousBookmark,
        M::NextMark(pen),
        M::PreviousMark(pen),
        M::NextChange,
        M::PreviousChange,
        M::Line(line),
    ])
}

fn query(rng: &mut Rng) -> Query {
    let (mode, find) = *rng.pick(&[
        (Mode::Text, "a"),
        (Mode::Text, "x"),
        (Mode::Text, "日"),
        (Mode::Text, "É"),
        (Mode::Text, "\n"),
        (Mode::Text, ""),
        (Mode::Escapes, "\\r\\n"),
        (Mode::Escapes, "\\n"),
        (Mode::Escapes, "\\x61"),
        (Mode::Regex, "^|a"),
        (Mode::Regex, "$"),
        (Mode::Regex, "[ab]?$"),
        (Mode::Regex, "\\n"),
        (Mode::Regex, "\\r"),
        (Mode::Regex, "\\s+"),
        (Mode::Regex, "(a|é)?(b)?"),
        (Mode::Regex, "."),
        (Mode::Regex, ".+"),
        (Mode::Regex, "(?<=a)|b"),
        (Mode::Regex, "(.)\\1"),
        (Mode::Regex, "("),
        (Mode::Regex, "\\b"),
    ]);
    Query {
        find: find.into(),
        mode,
        match_case: rng.below(2) == 0,
        whole_word: rng.below(4) == 0,
        dot_all: rng.below(4) == 0,
    }
}

fn sort(rng: &mut Rng) -> Sort {
    Sort {
        key: *rng.pick(&[
            SortKey::Exact,
            SortKey::Natural,
            SortKey::Number,
            SortKey::Length,
        ]),
        descending: rng.below(2) == 0,
    }
}

fn lines(rng: &mut Rng) -> LineOperation {
    use LineOperation as L;
    let blanks = *rng.pick(&[
        Blanks::Trailing,
        Blanks::Leading,
        Blanks::Both,
        Blanks::Inner,
    ]);
    let (sort, leading_only) = (sort(rng), rng.below(2) == 0);
    let width = *rng.pick(&[None, Some(0), Some(1), Some(6), Some(usize::MAX)]);
    *rng.pick(&[
        L::Sort(sort),
        L::Reverse,
        L::Shuffle,
        L::RemoveDuplicates,
        L::RemoveConsecutiveDuplicates,
        L::RemoveEmpty,
        L::CollapseEmpty,
        L::Trim(blanks),
        L::TabsToSpaces { leading_only },
        L::SpacesToTabs,
        L::Wrap(width),
    ])
}

fn convert(rng: &mut Rng) -> Convert {
    *rng.pick(&[
        Convert::Base64Encode,
        Convert::Base64Decode,
        Convert::UrlEncode,
        Convert::UrlDecode,
        Convert::HexEncode,
        Convert::HexDecode,
        Convert::HtmlEncode,
        Convert::HtmlDecode,
        Convert::JsonEscape,
        Convert::JsonUnescape,
        Convert::JsonFormat,
        Convert::JsonMinify,
        Convert::XmlFormat,
        Convert::XmlMinify,
        Convert::UnicodeCompose,
        Convert::UnicodeDecompose,
    ])
}

fn sequence(rng: &mut Rng) -> Sequence {
    let number = |rng: &mut Rng| *rng.pick(&[0, 1, -7, 30, i64::MAX, i64::MIN]);
    Sequence {
        start: number(rng),
        step: number(rng),
        repeat: rng.below(3) as u32,
        digits: rng.below(4) as u32,
        base: *rng.pick(&[0, 2, 10, 16, 26, 99]),
        capitals: rng.below(2) == 0,
    }
}

/// Every command there is, each about as often as any other.
fn command(rng: &mut Rng) -> Command {
    use Command as C;
    let to_type = [
        "(", ")", "{", "}", "[", "\"", "'", "`", "é", "😀", "a", "e", ":", "*", "/", ">", "-", " ",
    ];
    let to_insert = ["a\r\nb", "\n", "\r", "日本", "", "  c\n", "\t"];
    let with = ["", "$0", "\n$0", "$1x$2", "日", "\\n", "\\U$0"];
    let action = *rng.pick(&[
        LineAction::Copy,
        LineAction::Cut,
        LineAction::Remove,
        LineAction::Keep,
    ]);
    let is_on = rng.below(2) == 0;
    let pen = rng.below(9) as u8;
    match rng.below(72) {
        0..4 => C::Type((*rng.pick(&to_type)).into()),
        4 | 5 => C::Insert((*rng.pick(&to_insert)).into()),
        6 | 7 => C::NewLine,
        8 => C::NewLinePlain,
        9 => C::NewLineAbove,
        10 => C::NewLineBelow,
        11 => C::Tab,
        12 => C::Indent,
        13 => C::Outdent,
        14 | 15 => C::Delete(motion(rng)),
        16 => C::Transpose,
        17 => C::Cut,
        18 => C::Copy,
        19 => C::CopyAppend,
        20 | 21 => C::Paste,
        22 => C::PastePlain,
        23 => C::Undo,
        24 => C::Redo,
        25 | 26 => C::Move(motion(rng)),
        27 | 28 => C::Extend(motion(rng)),
        29 => C::SelectAll,
        30 => C::SelectLine,
        31 => C::SelectWord,
        32 => C::SelectParagraph,
        33 => C::SelectBrackets,
        34 => C::Expand,
        35 => C::Shrink,
        36 => C::SwapEnds,
        37 => C::Collapse { to_end: is_on },
        38 => C::Cancel,
        39 => C::AddCaretAbove,
        40 => C::AddCaretBelow,
        41 => C::SelectNext,
        42 => C::SelectPrevious,
        43 => C::SkipNext,
        44 => C::SelectAllOccurrences,
        45 => C::RemoveLastCaret,
        46 => C::SplitIntoLines,
        47 => C::SelectMatches(query(rng)),
        48 => C::FilterSelections {
            query: query(rng),
            keep: is_on,
        },
        49 => C::SplitSelections(query(rng)),
        50 => C::AlignCarets,
        51 => C::Arrange({
            let sort = sort(rng);
            *rng.pick(&[
                Arrangement::RotateForward,
                Arrangement::RotateBackward,
                Arrangement::Sort(sort),
                Arrangement::Reverse,
            ])
        }),
        52 => C::InsertSequence(sequence(rng)),
        53 => (*rng.pick(&[C::DuplicateLines, C::DeleteLines])).clone(),
        54 => (*rng.pick(&[C::MoveLinesUp, C::MoveLinesDown])).clone(),
        55 => C::JoinLines,
        56 | 57 => C::Lines(lines(rng)),
        58 => C::ConvertLineEndings(*rng.pick(&[LineEnding::Lf, LineEnding::CrLf, LineEnding::Cr])),
        59 => C::ChangeCase(*rng.pick(&Case::ALL)),
        60 => C::Convert(convert(rng)),
        61 => C::Hash(*rng.pick(&Digest::ALL)),
        62 => (*rng.pick(&[C::ToggleLineComment, C::ToggleBlockComment])).clone(),
        63 => match is_on {
            true => C::FindNext(query(rng)),
            false => C::FindPrevious(query(rng)),
        },
        64 => C::Replace {
            query: query(rng),
            with: (*rng.pick(&with)).into(),
            preserve_case: is_on,
        },
        65 => C::ReplaceAll {
            query: query(rng),
            with: (*rng.pick(&with)).into(),
            preserve_case: rng.below(3) == 0,
            in_selection: is_on,
        },
        66 => C::MatchingLines {
            query: query(rng),
            action,
        },
        67 => (*rng.pick(&[
            C::ToggleBookmark,
            C::ClearBookmarks,
            C::InvertBookmarks,
            C::BookmarkedLines(action),
        ]))
        .clone(),
        68 => C::BookmarkMatches(query(rng)),
        69 => match rng.below(3) {
            0 => C::ToggleMark(pen),
            1 => C::MarkMatches {
                query: query(rng),
                pen,
            },
            _ => C::ClearMarks(is_on.then_some(pen)),
        },
        70 => (*rng.pick(&[
            C::Fold,
            C::Unfold,
            C::ToggleFold,
            C::FoldAll,
            C::UnfoldAll,
            C::FoldLevel(pen),
        ]))
        .clone(),
        _ => C::RevertChange,
    }
}

/// Every end of a selection is a place where a caret can be, and they are in
/// order.
fn check(editor: &Editor, text: &Text) {
    let mut last = 0;
    for selection in editor.selections().iter() {
        for offset in [selection.anchor, selection.head] {
            assert_eq!(text.clip(offset, Bias::Left), offset);
            let display = editor.display();
            assert!(display.row_of(text, offset) < display.row_count());
        }
        assert!(selection.start() >= last);
        last = selection.end();
    }
}

#[test]
fn any_command_in_any_order() {
    let mut rng = Rng::new(3);
    for round in 0..150 {
        let source: String = (0..rng.below(40)).map(|_| *rng.pick(PIECES)).collect();
        let language = *rng.pick(LANGUAGES);
        // Only to be seen if something goes wrong.
        println!("round {round}, {language}: {source:?}");
        let mut bench = Bench::in_language(language, "");
        bench.document = {
            let registry = Registry::builtin();
            let language = registry.by_name(language).unwrap();
            Document::new(Text::from(source), registry, language)
        };
        bench.editor = Editor::new(&bench.document, Arc::new(CellMetrics));
        bench.options = Options {
            auto_close: rng.below(4) > 0,
            auto_indent: rng.below(4) > 0,
            continue_lists: rng.below(4) > 0,
            word_stop: *rng.pick(&[WordStop::Start, WordStop::End]),
            copy_whole_line: rng.below(4) > 0,
            line_length: *rng.pick(&[1, 20, 80]),
        };
        let start = bench.document.text().clone();
        let mut beside = Editor::new(&bench.document, Arc::new(CellMetrics));
        for editor in [&mut bench.editor, &mut beside] {
            if rng.below(2) == 0 {
                let width = *rng.pick(&[1.0, 7.0, 30.0]);
                let how = *rng.pick(&[WrapIndent::None, WrapIndent::Aligned]);
                editor
                    .display_mut()
                    .configure(&start, None, 4, Some(width), how);
            }
        }
        for _ in 0..60 {
            let text = bench.document.text().clone();
            let editor = &mut bench.editor;
            match rng.below(36) {
                0..3 => {
                    let shown: Vec<_> = (0..text.line_count())
                        .filter(|_| rng.below(2) == 0)
                        .map(|line| line..line + 1)
                        .collect();
                    println!("filter {shown:?}");
                    let filter = (rng.below(2) == 0).then_some(&shown[..]);
                    editor.sync(&bench.document);
                    editor.display_mut().set_filter(&text, filter);
                }
                3..6 => {
                    let rows = editor.display().row_count();
                    let corner = |rng: &mut Rng| (rng.below(rows + 2), rng.below(12) as f64 - 1.0);
                    let (from, to) = (corner(&mut rng), corner(&mut rng));
                    println!("column {from:?} {to:?}");
                    editor.select_column(&mut bench.document, from, to);
                }
                6 | 7 => {
                    let line = rng.below(text.line_count());
                    println!("fold at {line}");
                    editor.toggle_fold_at(&mut bench.document, line);
                }
                8..11 => {
                    let mut offset = || rng.below(text.len() + 2);
                    let list = [
                        Selection::new(offset(), offset()),
                        Selection::caret(offset()),
                        Selection::new(offset(), offset()),
                    ];
                    println!("select {list:?}");
                    editor.select(&mut bench.document, Selections::new(list, 1));
                }
                // The other view of it has a turn.
                11..16 => {
                    println!("the other view");
                    std::mem::swap(editor, &mut beside);
                    editor.sync(&bench.document);
                }
                _ => {}
            }
            let command = command(&mut rng);
            println!("{:?}\n{command:?}", bench.show());
            bench.run(command);
            let text = bench.document.text();
            assert_eq!(bench.document.line_endings(), text.line_endings());
            check(&bench.editor, text);
            if rng.below(3) == 0 {
                beside.sync(&bench.document);
                check(&beside, text);
            }
            if text.len() > 4000 {
                break;
            }
        }
        let end = bench.document.text().clone();
        let mut steps = 0;
        while bench.document.can_undo() {
            bench.run(Command::Undo);
            check(&bench.editor, bench.document.text());
            steps += 1;
        }
        assert_eq!(bench.document.text(), &start);
        for _ in 0..steps {
            bench.run(Command::Redo);
        }
        assert_eq!(bench.document.text(), &end);
        beside.sync(&bench.document);
        check(&beside, &end);
    }
}
