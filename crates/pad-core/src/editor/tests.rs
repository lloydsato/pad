//! Commands, tried out on small texts.
//!
//! In these, `|` is a caret and `«…»` is selected, with the caret at the `»`.
//! `»…«` is selected backwards.

use std::sync::Arc;

use super::*;
use crate::{
    command::{Arrangement, LineOperation, Motion, Sequence},
    display::{CellMetrics, WrapIndent},
    line_ending::LineEnding,
    search::Query,
    syntax::Registry,
    testing::Rng,
    transform::{Blanks, Case, Convert, Sort, SortKey},
};

struct Bench {
    document: Document,
    editor: Editor,
    options: Options,
    clip: Clip,
    now: Duration,
}

fn read(marked: &str) -> (String, Selections) {
    let mut text = String::new();
    let mut list = Vec::new();
    let mut open: Option<(char, usize)> = None;
    for c in marked.chars() {
        match (c, open) {
            ('|', _) => list.push(Selection::caret(text.len())),
            ('«' | '»', None) => open = Some((c, text.len())),
            ('»', Some(('«', start))) => {
                list.push(Selection::new(start, text.len()));
                open = None;
            }
            ('«', Some(('»', start))) => {
                list.push(Selection::new(text.len(), start));
                open = None;
            }
            _ => text.push(c),
        }
    }
    let last = list.len().max(1) - 1;
    (text, Selections::new(list, last))
}

impl Bench {
    fn new(marked: &str) -> Self {
        Self::in_language("rust", marked)
    }

    fn in_language(language: &str, marked: &str) -> Self {
        let (text, selections) = read(marked);
        let registry = Registry::builtin();
        let language = registry.by_name(language).unwrap();
        let mut document = Document::new(Text::from(text), registry, language);
        let mut editor = Editor::new(&document, Arc::new(CellMetrics));
        editor.select(&mut document, selections);
        Self {
            document,
            editor,
            options: Options {
                word_stop: WordStop::End,
                ..Options::default()
            },
            clip: Clip::default(),
            now: Duration::ZERO,
        }
    }

    fn outcome(&mut self, command: Command) -> Outcome {
        self.now += Duration::from_millis(100);
        let mut cx = Context {
            now: self.now,
            clip: std::mem::take(&mut self.clip),
            page_rows: 4,
            ..Context::new(&self.options)
        };
        // Highlighting runs along, as it does in the app.
        let (highlighter, text) = self.document.syntax();
        highlighter.advance(text, usize::MAX, usize::MAX);
        let outcome = self.editor.run(&mut self.document, &command, &mut cx);
        self.clip = cx.clip;
        outcome
    }

    fn run(&mut self, command: Command) -> &mut Self {
        self.outcome(command);
        self
    }

    fn play(&mut self, commands: &[Command], times: Times) -> Played {
        let mut cx = Context::new(&self.options);
        cx.now = self.now;
        self.editor
            .play(&mut self.document, commands, times, &mut cx)
    }

    fn type_in(&mut self, text: &str) -> &mut Self {
        for c in text.chars() {
            self.run(match c {
                '\n' => Command::NewLine,
                '\t' => Command::Tab,
                '⌫' => Command::Delete(Motion::Left),
                c => Command::Type(c.into()),
            });
        }
        self
    }

    fn show(&self) -> String {
        let text = self.document.text().to_string();
        let mut marks: Vec<(usize, char)> = Vec::new();
        for selection in self.editor.selections().iter() {
            if selection.is_empty() {
                marks.push((selection.head, '|'));
            } else {
                let (start, end) = if selection.is_reversed() {
                    ('»', '«')
                } else {
                    ('«', '»')
                };
                marks.push((selection.start(), start));
                marks.push((selection.end(), end));
            }
        }
        let mut shown = text;
        for (at, mark) in marks.into_iter().rev() {
            shown.insert(at, mark);
        }
        shown
    }
}

#[track_caller]
fn check(before: &str, command: Command, after: &str) {
    check_in("rust", before, command, after);
}

#[track_caller]
fn check_in(language: &str, before: &str, command: Command, after: &str) {
    let mut bench = Bench::in_language(language, before);
    let original = bench.document.text().to_string();
    bench.run(command.clone());
    assert_eq!(bench.show(), after, "{command:?}");
    if bench.document.text().to_string() != original {
        // Whatever it did, one undo takes it back, selections and all.
        bench.run(Command::Undo);
        assert_eq!(bench.show(), before, "undoing {command:?}");
        bench.run(Command::Redo);
        assert_eq!(bench.show(), after, "redoing {command:?}");
    }
}

#[track_caller]
fn check_typing(language: &str, before: &str, typed: &str, after: &str) {
    let mut bench = Bench::in_language(language, before);
    bench.type_in(typed);
    assert_eq!(bench.show(), after, "typing {typed:?}");
}

#[test]
fn brackets_and_quotes_close_themselves() {
    check_typing("rust", "|", "f(a[1", "f(a[1|])");
    check_typing("rust", "|", "f(a[1])", "f(a[1])|");
    check_typing("rust", "|", "(⌫", "|");
    check_typing("rust", "|", "\"a\"", "\"a\"|");
    // Not in front of a word, after one, or inside a string or comment.
    check_typing("rust", "|abc", "(", "(|abc");
    check_typing("javascript", "don|", "'", "don'|");
    check_typing("rust", "// it|", "'", "// it'|");
    check_typing("rust", "\"a |\"", "(", "\"a (|)\"");
    check_typing("python", "|", "f\"x", "f\"x|\"");
    // A bracket that was there before is not stepped over.
    check_typing("rust", "f(|)", ")", "f()|)");
    // Plain text never does any of this.
    check_typing("text", "|", "(\"", "(\"|");
    // Several carets at once.
    check_typing("rust", "|\n|", "(1)", "(1)|\n(1)|");
}

#[test]
fn quotes_and_brackets_wrap_a_selection() {
    check("a «b c» d", Command::Type("(".into()), "a («b c») d");
    check("a »b c« d", Command::Type("\"".into()), "a \"»b c«\" d");
    check("«a» «b»", Command::Type("[".into()), "[«a»] [«b»]");
    check_in("markdown", "a «b»", Command::Type("*".into()), "a *«b»*");
    check("«a»", Command::Type("x".into()), "x|");
}

#[test]
fn new_lines_follow_the_code() {
    check("fn f() {|}", Command::NewLine, "fn f() {\n    |\n}");
    check("  let a = 1;|", Command::NewLine, "  let a = 1;\n  |");
    check("    |", Command::NewLine, "\n    |");
    check("  a |  b", Command::NewLine, "  a \n  |b");
    check("call(a,|", Command::NewLine, "call(a,\n    |");
    check("// like {|", Command::NewLine, "// like {\n|");
    check("let s = \"{|", Command::NewLine, "let s = \"{\n|");
    check_in("python", "if x:|", Command::NewLine, "if x:\n    |");
    check_in("python", "  # note:|", Command::NewLine, "  # note:\n  |");
    check_in("ruby", "def go|", Command::NewLine, "def go\n  |");
    check("\ta {|", Command::NewLine, "\ta {\n\t\t|");
    check("  a|b", Command::NewLineBelow, "  ab\n  |");
    check("  a|b", Command::NewLineAbove, "  |\n  ab");
    check("x|y", Command::NewLinePlain, "x\n|y");
}

#[test]
fn closing_a_block_lines_up_with_where_it_opened() {
    check_typing(
        "rust",
        "  if a {\n      b\n      |",
        "}",
        "  if a {\n      b\n  }|",
    );
    check_typing(
        "python",
        "if x:\n    y\n    |",
        "else:",
        "if x:\n    y\nelse:|",
    );
    check_typing("ruby", "if x\n  y\n  |", "end", "if x\n  y\nend|");
    // Already where it belongs.
    check_typing("python", "if x:\n    y\n|", "else:", "if x:\n    y\nelse:|");
    // One undo takes back the bracket and the indentation together.
    let mut bench = Bench::new("{\n    |");
    bench.type_in("}");
    assert_eq!(bench.show(), "{\n}|");
    bench.run(Command::Undo);
    assert_eq!(bench.show(), "{\n    |");
}

#[test]
fn lists_and_comments_go_on() {
    check_in("markdown", "- a|", Command::NewLine, "- a\n- |");
    check_in("markdown", "- |", Command::NewLine, "|");
    check_in("markdown", "  9. a|", Command::NewLine, "  9. a\n  10. |");
    check_in("markdown", "- [x] a|", Command::NewLine, "- [x] a\n- [ ] |");
    check_in("markdown", "> a|", Command::NewLine, "> a\n> |");
    check_in("text", "* a| b", Command::NewLine, "* a\n* |b");
    check_in("markdown", "3.14 is pi|", Command::NewLine, "3.14 is pi\n|");
    check("/// a|", Command::NewLine, "/// a\n/// |");
    check("/**|", Command::NewLine, "/**\n * |\n */");
    check("/** a|\n */", Command::NewLine, "/** a\n * |\n */");
    check(" * a|", Command::NewLine, " * a\n * |");
    check("let a = 2 * 3;|", Command::NewLine, "let a = 2 * 3;\n|");
}

#[test]
fn tab_and_backspace_know_about_indentation() {
    check("|a", Command::Tab, "    |a");
    check("ab|c", Command::Tab, "ab  |c");
    check("    b\na|", Command::Tab, "    b\na   |");
    check("«a\n\nb»", Command::Tab, "«    a\n\n    b»");
    check("«a\n»b", Command::Indent, "«    a\n»b");
    check("      a|", Command::Outdent, "  a|");
    check("«\ta\n b»", Command::Outdent, "«a\nb»");
    check("    |a", Command::Delete(Motion::Left), "|a");
    check("      |a", Command::Delete(Motion::Left), "    |a");
    check("a    |b", Command::Delete(Motion::Left), "a   |b");
    check("é👩‍👧|", Command::Delete(Motion::Left), "é|");
}

#[test]
fn deleting() {
    check(
        "one two| three",
        Command::Delete(Motion::WordLeft),
        "one | three",
    );
    check(
        "one| two three",
        Command::Delete(Motion::WordRight),
        "one| three",
    );
    check("fooBar|", Command::Delete(Motion::SubwordLeft), "foo|");
    check("ab\n  cd|e", Command::Delete(Motion::LineStart), "ab\n|e");
    check("ab\n|cd", Command::Delete(Motion::LineStart), "ab|cd");
    check("a|b\nc", Command::Delete(Motion::LineEnd), "a|\nc");
    check("a|\nc", Command::Delete(Motion::LineEnd), "a|c");
    check("a|\r\nc", Command::Delete(Motion::Right), "a|c");
    check("«ab»c «d»", Command::Delete(Motion::Left), "|c |");
    // Two carets in the same word delete it once.
    check("ab|cd| e", Command::Delete(Motion::WordLeft), "| e");
    check("ab|c", Command::Transpose, "acb|");
    check("abc|", Command::Transpose, "acb|");
}

#[test]
fn moving() {
    let go = |before: &str, motion: Motion, after: &str| {
        check(before, Command::Move(motion), after);
    };
    go("a«b»c", Motion::Left, "a|bc");
    go("a«b»c", Motion::Right, "ab|c");
    go("  ab|c", Motion::RowStart, "  |abc");
    go("  |abc", Motion::RowStart, "|  abc");
    go("one. |two", Motion::WordRight, "one. two|");
    go("a\n|\nb\nc", Motion::ParagraphDown, "a\n\nb\nc|");
    go("a\n\nb\n|c", Motion::ParagraphUp, "a\n|\nb\nc");
    go("a\nb|\nc", Motion::Line(3), "a\nb\n|c");
    go("a\nb|\nc", Motion::Line(99), "a\nb\n|c");
    go("|(a[1])", Motion::MatchingBracket, "(a[1])|");
    go("(a[1])|", Motion::MatchingBracket, "|(a[1])");
    go("(a|b)", Motion::MatchingBracket, "(ab|)");
    go("1\n2\n3\n4\n5\n|6", Motion::PageUp, "1\n2\n|3\n4\n5\n6");
    check("a|bc", Command::Extend(Motion::Right), "a«b»c");
    check("»ab«c", Command::SwapEnds, "«ab»c");
    check("»ab«c", Command::Collapse { to_end: true }, "ab|c");
    check(
        "ab\nc|d",
        Command::Extend(Motion::Up),
        "ab\n»c«d".replace("ab\n»c«d", "a»b\nc«d").as_str(),
    );
}

#[test]
fn folded_lines_are_stepped_over() {
    let mut bench = Bench::new("a {|\n  b\n}\nc");
    bench.run(Command::Fold);
    assert_eq!(bench.editor.display().row_count(), 3);
    bench.run(Command::Move(Motion::Right));
    assert_eq!(bench.show(), "a {\n  b\n|}\nc");
    bench.run(Command::Move(Motion::Left));
    assert_eq!(bench.show(), "a {|\n  b\n}\nc");
    bench.run(Command::Move(Motion::Line(2)));
    assert_eq!(
        bench.editor.display().row_count(),
        4,
        "going there opens it"
    );
    bench.run(Command::FoldAll);
    assert_eq!(bench.show(), "a {|\n  b\n}\nc");
    bench.run(Command::UnfoldAll);
    assert_eq!(bench.editor.display().row_count(), 4);
}

#[test]
fn copying_and_pasting() {
    let mut bench = Bench::new("«one» «two»\n");
    bench.run(Command::Copy);
    assert_eq!(bench.clip.text, "one\ntwo");
    bench
        .run(Command::Collapse { to_end: true })
        .run(Command::Paste);
    assert_eq!(bench.show(), "oneone| twotwo|\n");

    // With nothing selected it is the whole line, and it goes above.
    let mut bench = Bench::new("one\ntw|o");
    bench.run(Command::Copy).run(Command::Paste);
    assert_eq!(bench.show(), "one\ntwo\ntw|o");
    bench.run(Command::Cut);
    assert_eq!(bench.show(), "one\ntwo|");

    // One line for each caret.
    let mut bench = Bench::new("|\n|");
    bench.clip = Clip::plain("x\ny\n");
    bench.run(Command::Paste);
    assert_eq!(bench.show(), "x|\ny|");

    // Line endings become what the document uses.
    let mut bench = Bench::new("a\r\nb|");
    bench.clip = Clip::plain("1\n2");
    bench.run(Command::Paste);
    assert_eq!(bench.document.text().to_string(), "a\r\nb1\r\n2");
    bench.run(Command::CopyAppend);
    assert_eq!(bench.clip.text, "1\n2\r\n2\r\n");
}

#[test]
fn rectangles_stay_rectangles() {
    let mut bench = Bench::new("abc\nd\nefg|");
    bench
        .editor
        .select_column(&mut bench.document, (0, 1.0), (2, 2.0));
    assert_eq!(bench.show(), "a«b»c\nd|\ne«f»g");
    bench.run(Command::Copy);
    assert_eq!(
        bench.clip.shape,
        ClipShape::Column(vec!["b".into(), "".into(), "f".into()])
    );

    let mut target = Bench::new("12|\n3");
    target.clip = bench.clip.clone();
    target.run(Command::Paste);
    assert_eq!(target.document.text().to_string(), "12b\n3 \n  f");

    // Typing in the empty space after a short line fills it with spaces.
    let mut bench = Bench::new("abcd\n\nabcd|");
    bench
        .editor
        .select_column(&mut bench.document, (0, 3.0), (2, 3.0));
    bench.type_in("x");
    assert_eq!(bench.show(), "abcx|d\n   x|\nabcx|d");
    bench.run(Command::Undo);
    assert_eq!(bench.document.text().to_string(), "abcd\n\nabcd");
}

#[test]
fn growing_and_shrinking() {
    let mut bench = Bench::new("let a = f(\"one t|wo\", 3);");
    for expected in [
        "let a = f(\"one «two»\", 3);",
        "let a = f(\"«one two»\", 3);",
        "let a = f(«\"one two\"», 3);",
        "let a = f(«\"one two\", 3»);",
        "let a = f«(\"one two\", 3)»;",
        "«let a = f(\"one two\", 3);»",
    ] {
        bench.run(Command::Expand);
        assert_eq!(bench.show(), expected);
    }
    bench.run(Command::Shrink).run(Command::Shrink);
    assert_eq!(bench.show(), "let a = f(«\"one two\", 3»);");

    check("f(a|)", Command::SelectBrackets, "f(«a»)");
    check("f(«a»)", Command::SelectBrackets, "f«(a)»");
    check("{f«(a)»}", Command::SelectBrackets, "{«f(a)»}");
    check("a\nb|\nc", Command::SelectLine, "a\n«b\n»c");
    check("a\n«b\n»c", Command::SelectLine, "a\n«b\nc»");
    check(
        "a\n\nb\nc|\n\nd",
        Command::SelectParagraph,
        "a\n\n«b\nc»\n\nd",
    );
}

#[test]
fn several_carets() {
    let mut bench = Bench::new("foo| food foo\nfoo");
    bench.run(Command::SelectNext);
    assert_eq!(bench.show(), "«foo» food foo\nfoo");
    bench.run(Command::SelectNext);
    assert_eq!(bench.show(), "«foo» food «foo»\nfoo");
    bench.run(Command::SkipNext);
    assert_eq!(bench.show(), "«foo» food foo\n«foo»");
    bench.run(Command::RemoveLastCaret);
    assert_eq!(bench.show(), "«foo» food foo\nfoo");
    bench.run(Command::SelectAllOccurrences);
    // Started from a selection this time, so parts of words count.
    assert_eq!(bench.show(), "«foo» «foo»d «foo»\n«foo»");
    bench.run(Command::Cancel);
    assert_eq!(bench.show(), "«foo» food foo\nfoo");
    bench.run(Command::Cancel);
    assert_eq!(bench.show(), "foo| food foo\nfoo");
    assert!(bench.outcome(Command::Cancel).failed);

    check(
        "fo|o a\nfoo",
        Command::SelectAllOccurrences,
        "«foo» a\n«foo»",
    );
    check("abc\na|bc\nabc", Command::AddCaretBelow, "abc\na|bc\na|bc");
    check("a«b»c\nabc", Command::AddCaretBelow, "a«b»c\na«b»c");
    check("«a\nbc\n»d", Command::SplitIntoLines, "«a»\n«bc»\nd");
    check(
        "«a1 b2»",
        Command::SelectMatches(Query::regex("[a-z]")),
        "«a»1 «b»2",
    );
    check(
        "«a, b,c»",
        Command::SplitSelections(Query::regex(", ?")),
        "«a», «b»,«c»",
    );
    check(
        "«a1» «b» «c3»",
        Command::FilterSelections {
            query: Query::regex(r"\d"),
            keep: true,
        },
        "«a1» b «c3»",
    );
    check(
        "a |= 1\nbcd |= 2",
        Command::AlignCarets,
        "a   |= 1\nbcd |= 2",
    );
    check("a| b|\nccc| d|", Command::AlignCarets, "a  | b|\nccc| d|");
    check(
        "«a» «bb» «c»",
        Command::Arrange(Arrangement::RotateForward),
        "«c» «a» «bb»",
    );
    check(
        "«c» «a»",
        Command::Arrange(Arrangement::Sort(Sort::default())),
        "«a» «c»",
    );
    check(
        "«x\ny»",
        Command::InsertSequence(Sequence {
            digits: 2,
            ..Sequence::default()
        }),
        "01|x\n02|y",
    );
}

#[test]
fn moving_and_copying_lines() {
    check("a\nb|\nc", Command::MoveLinesUp, "b|\na\nc");
    check("a\nb|\nc", Command::MoveLinesDown, "a\nc\nb|");
    check("a\nb\nc|", Command::MoveLinesUp, "a\nc|\nb");
    check("a\n«b\nc»\nd", Command::MoveLinesDown, "a\nd\n«b\nc»");
    check("«a»\nb\nc|\nd", Command::MoveLinesDown, "b\n«a»\nd\nc|");
    check("a|\nb", Command::MoveLinesUp, "a|\nb");
    check("a\r\nb|", Command::MoveLinesUp, "b|\r\na");
    check("a\n|b", Command::MoveLinesUp, "|b\na");
    check("|a\nb", Command::MoveLinesDown, "b\n|a");

    check("a|b\nc", Command::DuplicateLines, "ab\na|b\nc");
    check("a\nb|", Command::DuplicateLines, "a\nb\nb|");
    check("a «b» c", Command::DuplicateLines, "a b«b» c");
    check("«a\nb»\nc", Command::DuplicateLines, "a\nb\n«a\nb»\nc");

    check("a\nbc|d\nefg", Command::DeleteLines, "a\nef|g");
    check("a\nb|", Command::DeleteLines, "a|");
    check("|", Command::DeleteLines, "|");
    check("«a\nb\n»c", Command::DeleteLines, "|c");

    check("a|  \n   b\nc", Command::JoinLines, "a| b\nc");
    check("«f(\n  a,\n  b\n)»", Command::JoinLines, "«f(a, b)»");
    check("a|\n\nb", Command::JoinLines, "a|\nb");
}

#[test]
fn sorting_and_tidying_lines() {
    let sort = |key, descending| Command::Lines(LineOperation::Sort(Sort { key, descending }));
    check("b\na\nc|\n", sort(SortKey::Exact, false), "a\nb\nc|\n");
    check("x\n«b\na»\nc", sort(SortKey::Exact, false), "x\n«a\nb»\nc");
    check("«1 b\n2 a»", sort(SortKey::Number, true), "«2 a\n1 b»");
    // By what is selected on each line.
    check("1 «b»\n2 «a»", sort(SortKey::Exact, false), "2 «a»\n1 «b»");
    check(
        "«a\nb\nc»",
        Command::Lines(LineOperation::Reverse),
        "«c\nb\na»",
    );
    check(
        "a\nb\na\nb|",
        Command::Lines(LineOperation::RemoveDuplicates),
        "a\nb|",
    );
    check(
        "a\n\n \nb|\n",
        Command::Lines(LineOperation::CollapseEmpty),
        "a\n\nb|\n",
    );
    check(
        "\na\n\nb|",
        Command::Lines(LineOperation::RemoveEmpty),
        "a\nb|",
    );
    check(
        "a  \n  b|\t\n",
        Command::Lines(LineOperation::Trim(Blanks::Trailing)),
        "a\n  b|\n",
    );
    check(
        "\ta|\tb",
        Command::Lines(LineOperation::TabsToSpaces {
            leading_only: false,
        }),
        "    a|   b",
    );
    check(
        "aa bb cc|",
        Command::Lines(LineOperation::Wrap(Some(5))),
        "aa bb\ncc|",
    );
    let mut bench = Bench::new("a\nb|");
    let outcome = bench.outcome(Command::Lines(LineOperation::RemoveDuplicates));
    assert!(outcome.failed);
    assert_eq!(outcome.message.unwrap(), "There are no duplicate lines");

    let mut bench = Bench::new("a\r\nb\nc|");
    let outcome = bench.outcome(Command::ConvertLineEndings(LineEnding::Lf));
    assert_eq!(outcome.message.unwrap(), "Changed 1 line ending to LF");
    assert_eq!(bench.document.text().to_string(), "a\nb\nc");
}

#[test]
fn comments() {
    check("  a|\n", Command::ToggleLineComment, "  // a|\n");
    check("  // a|\n", Command::ToggleLineComment, "  a|\n");
    check(
        "«  a\n\n    b»",
        Command::ToggleLineComment,
        "«  // a\n\n  //   b»",
    );
    check(
        "«  // a\n\n  //   b»",
        Command::ToggleLineComment,
        "«  a\n\n    b»",
    );
    check("«// a\nb»", Command::ToggleLineComment, "«// // a\n// b»");
    check_in("html", "<b>|", Command::ToggleLineComment, "<!-- <b> -->|");
    check_in("html", "<!-- <b> -->|", Command::ToggleLineComment, "<b>|");
    check_in(
        "html",
        "<script>\nlet a|\n</script>",
        Command::ToggleLineComment,
        "<script>\n// let a|\n</script>",
    );
    check("a «b» c", Command::ToggleBlockComment, "a «/* b */» c");
    check("a «/* b */» c", Command::ToggleBlockComment, "a «b» c");
    check("a|", Command::ToggleBlockComment, "a/* | */");
    let outcome = Bench::in_language("text", "a|").outcome(Command::ToggleLineComment);
    assert_eq!(outcome.message.unwrap(), "Plain Text has no comments");
}

#[test]
fn changing_text() {
    check("max_si|ze", Command::ChangeCase(Case::Upper), "MAX_SI|ZE");
    check("«max_size»", Command::ChangeCase(Case::Camel), "«maxSize»");
    check("«a b»", Command::Convert(Convert::UrlEncode), "«a%20b»");
    check_in(
        "json",
        "{\"a\":1}|",
        Command::Convert(Convert::JsonFormat),
        "|{\n  \"a\": 1\n}",
    );
    let outcome = Bench::new("a|").outcome(Command::Convert(Convert::UrlEncode));
    assert_eq!(outcome.message.unwrap(), "Select some text first");
    let outcome = Bench::new("«%»").outcome(Command::Convert(Convert::Base64Decode));
    assert!(outcome.failed);
}

#[test]
fn finding_and_replacing() {
    let mut bench = Bench::new("|a b a\na");
    let next = Command::FindNext(Query::text("a"));
    for expected in ["«a» b a\na", "a b «a»\na", "a b a\n«a»"] {
        bench.run(next.clone());
        assert_eq!(bench.show(), expected);
    }
    let outcome = bench.outcome(next);
    assert_eq!(outcome.message.unwrap(), "Continued from the top");
    bench.run(Command::FindPrevious(Query::text("a")));
    assert_eq!(bench.show(), "a b a\n«a»");

    // Matches of nothing, such as the start of a line, are passed one by one.
    let mut bench = Bench::new("|a\nb\nc");
    let next = Command::FindNext(Query::regex("^"));
    for expected in ["a\n|b\nc", "a\nb\n|c", "|a\nb\nc"] {
        bench.run(next.clone());
        assert_eq!(bench.show(), expected);
    }

    let mut bench = Bench::new("|cat cat");
    let replace = Command::Replace {
        query: Query::text("cat"),
        with: "dog".into(),
        preserve_case: false,
    };
    bench.run(replace.clone());
    assert_eq!(bench.show(), "«cat» cat");
    bench.run(replace.clone());
    assert_eq!(bench.show(), "dog «cat»");

    let all = |in_selection| Command::ReplaceAll {
        query: Query::regex(r"(\w)1"),
        with: "$1$1".into(),
        preserve_case: false,
        in_selection,
    };
    check("a1 b1|", all(false), "aa bb|");
    check("«a1» b1", all(true), "«aa» b1");
    let outcome = Bench::new("x|").outcome(all(false));
    assert_eq!(outcome.message.unwrap(), "“(\\w)1” was not found");

    let lines = |action| Command::MatchingLines {
        query: Query::text("b"),
        action,
    };
    check("ab\nc\nb|", lines(LineAction::Remove), "c|");
    check("ab\nc\nb|", lines(LineAction::Keep), "ab\nb|");
}

#[test]
fn a_filter_limits_what_commands_touch() {
    let mut bench = Bench::in_language("text", "a1\nb\na2\nb\na3|");
    let text = bench.document.text().clone();
    bench
        .editor
        .display_mut()
        .set_filter(&text, Some(&[0..1, 2..3, 4..5]));
    bench.run(Command::SelectAll).run(Command::Copy);
    assert_eq!(bench.clip.text, "a1\na2\na3");
    bench.run(Command::Move(Motion::DocumentStart));
    bench.run(Command::Move(Motion::Down));
    assert_eq!(bench.show(), "a1\nb\n|a2\nb\na3");
    bench.run(Command::ReplaceAll {
        query: Query::regex("^"),
        with: "> ".into(),
        preserve_case: false,
        in_selection: false,
    });
    assert_eq!(bench.document.text().to_string(), "> a1\nb\n> a2\nb\n> a3");
    bench
        .run(Command::SelectAll)
        .run(Command::Delete(Motion::Left));
    assert_eq!(bench.document.text().to_string(), "b\nb\n");
}

#[test]
fn marks_bookmarks_and_changes() {
    let mut bench = Bench::new("one| two\nthree\nfour");
    bench.run(Command::ToggleMark(2));
    assert_eq!(bench.document.marks().iter().next().unwrap().range, 0..3);
    bench.run(Command::ToggleMark(2));
    assert!(bench.document.marks().is_empty());
    let outcome = bench.outcome(Command::MarkMatches {
        query: Query::text("o"),
        pen: 0,
    });
    assert_eq!(outcome.message.unwrap(), "Marked 3 matches");
    bench.run(Command::Move(Motion::NextMark(None)));
    assert_eq!(bench.show(), "one tw|o\nthree\nfour");

    bench
        .run(Command::ToggleBookmark)
        .run(Command::Move(Motion::Line(3)));
    bench
        .run(Command::ToggleBookmark)
        .run(Command::Move(Motion::NextBookmark));
    assert_eq!(bench.show(), "|one two\nthree\nfour");
    bench.run(Command::InvertBookmarks);
    assert_eq!(bench.document.bookmarks().collect::<Vec<_>>(), [1]);
    bench.run(Command::BookmarkedLines(LineAction::Cut));
    assert_eq!(bench.show(), "|one two\nfour");
    assert_eq!(bench.clip.text, "three\n");

    bench.run(Command::Move(Motion::LineEnd)).type_in("!");
    bench.run(Command::Move(Motion::DocumentEnd));
    bench.run(Command::Move(Motion::NextChange));
    assert_eq!(bench.show(), "|one two!\nfour");
    bench.run(Command::RevertChange);
    assert_eq!(bench.document.text().to_string(), "one two\nthree\nfour");
}

#[test]
fn a_second_view_keeps_up() {
    let mut bench = Bench::new("one|\ntwo");
    let mut other = Editor::new(&bench.document, Arc::new(CellMetrics));
    other.select(&mut bench.document, Selections::single(Selection::caret(7)));
    bench.type_in("\n!");
    other.sync(&bench.document);
    assert_eq!(other.selections().primary().head, 9);
    assert_eq!(other.display().row_count(), 3);
}

#[test]
fn a_read_only_document_can_be_read_but_not_changed() {
    let mut bench = Bench::new("a| b");
    bench.document.read_only = true;
    assert!(bench.outcome(Command::Type("x".into())).failed);
    assert!(!bench.outcome(Command::SelectAll).failed);
    assert_eq!(bench.show(), "«a b»");
}

// ----- playing macros --------------------------------------------------------------

use Command as C;
use Motion as M;

/// Plays a macro. One undo has to take all of it back.
#[track_caller]
fn check_play(before: &str, commands: &[Command], times: Times, after: &str, played: usize) {
    let mut bench = Bench::in_language("markdown", before);
    let original = bench.document.text().clone();
    let result = bench.play(commands, times);
    assert_eq!(bench.document.text().to_string(), after, "{commands:?}");
    assert_eq!(result.times, played, "{commands:?}");
    if *bench.document.text() != original {
        bench.run(C::Undo);
        assert_eq!(bench.show(), before, "undoing {commands:?}");
    }
}

fn typed(text: &str) -> Command {
    C::Type(text.to_owned())
}

#[test]
fn macros_go_from_line_to_line() {
    let end = Times::ToTheEnd;
    let bullets = [C::Move(M::RowStart), typed("- "), C::Move(M::Down)];
    check_play(
        "|one\ntwo\nthree",
        &bullets,
        end,
        "- one\n- two\n- three",
        3,
    );
    // Lines before the caret are none of its business, and neither is what
    // follows the last line break.
    check_play(
        "one\nt|wo\nthree\n",
        &bullets,
        end,
        "one\n- two\n- three\n",
        2,
    );
    check_play("one\n|", &bullets, end, "one\n- ", 1);

    // The caret gets to the end of a last line that is shorter.
    let commas = [C::Move(M::RowEnd), typed(","), C::Move(M::Down)];
    check_play(
        "|three\ntwo\n\none",
        &commas,
        end,
        "three,\ntwo,\n,\none,",
        4,
    );

    // Goes on before it does something.
    let after_the_first = [C::Move(M::Down), C::Move(M::RowStart), typed("- ")];
    check_play("|a\nb\nc", &after_the_first, end, "a\n- b\n- c", 2);
    check_play("|a\nb\nc\n", &after_the_first, end, "a\n- b\n- c\n", 2);

    // Does not eat up the last line.
    let first_letter = [
        C::Move(M::RowStart),
        C::Delete(M::Right),
        C::Move(M::Down),
        C::Move(M::RowStart),
    ];
    check_play("|four\nfive\nsix", &first_letter, end, "our\nive\nix", 3);

    // Without going up or down.
    let along = [C::Move(M::LineEnd), typed(";"), C::Move(M::Right)];
    check_play("|a\nb\nc", &along, end, "a;\nb;\nc;", 3);
    check_play("|a\nb\n", &along, end, "a;\nb;\n", 2);
}

#[test]
fn macros_go_up() {
    let bullets = [C::Move(M::RowStart), typed("- "), C::Move(M::Up)];
    let end = Times::ToTheEnd;
    check_play(
        "one\ntwo\nth|ree\nfour",
        &bullets,
        end,
        "- one\n- two\n- three\nfour",
        3,
    );
    check_play("\n|one", &bullets, end, "- \n- one", 2);
}

#[test]
fn macros_go_from_match_to_match() {
    let end = Times::ToTheEnd;
    let foo = || C::FindNext(Query::text("foo"));
    check_play("foo |foo a foo", &[foo(), typed("x")], end, "foo x a x", 2);
    // Matches that are still there are not taken twice.
    let marks = [foo(), C::Collapse { to_end: true }, typed("!")];
    check_play("foo| foo foo", &marks, end, "foo foo! foo!", 2);
    check_play("|foo foo", &marks, Times::Many(9), "foo! foo!", 2);
    let back = [C::FindPrevious(Query::text("foo")), typed("x")];
    check_play("foo foo |foo", &back, end, "x x foo", 2);
    // What cannot be found is not followed by the rest.
    for times in [Times::Once, Times::Many(3), end] {
        check_play("|bar", &[foo(), C::Delete(M::Right)], times, "bar", 0);
    }
}

#[test]
fn macros_remove_lines() {
    let end = Times::ToTheEnd;
    let delete = [C::DeleteLines];
    check_play("keep\n|x\ny", &delete, end, "keep", 2);
    check_play("keep\n|x\ny\n", &delete, end, "keep\n", 2);
    check_play("keep\nlong|er\nx\ny", &delete, end, "keep", 3);
    check_play("keep\n|x", &delete, end, "keep", 1);
    let cut = [C::SelectLine, C::Cut];
    check_play("keep\n|x\ny", &cut, end, "keep\n", 2);
    check_play("a\n|b\nc\nd", &[C::JoinLines], end, "a\nb c d", 2);
}

#[test]
fn macros_that_get_nowhere_end() {
    let end = Times::ToTheEnd;
    check_play("|a b", &[typed("x")], end, "xa b", 1);
    check_play("|a b", &[C::Move(M::Left)], end, "a b", 1);
    check_play("|a b", &[], end, "a b", 0);
    check_play("a b|", &[C::Delete(M::Left)], end, "a ", 1);
    check_play("|a\nb", &[C::DuplicateLines], end, "a\na\nb", 1);
    let words = [C::Move(M::WordRight), typed("_")];
    check_play("|a b c", &words, end, "a_ b_ c_", 3);
    // The number of times is the most, not a duty.
    let bullets = [C::Move(M::RowStart), typed("- "), C::Move(M::Down)];
    check_play("|a\nb", &bullets, Times::Many(10), "- a\n- b", 2);
    check_play("|a\nb\nc", &bullets, Times::Many(2), "- a\n- b\nc", 2);
    check_play("|a\nb", &bullets, Times::Once, "- a\nb", 1);
}

#[test]
fn what_a_macro_copies_can_be_pasted_by_it() {
    let swap = [
        C::Move(M::RowStart),
        C::Extend(M::Right),
        C::Cut,
        C::Move(M::RowEnd),
        C::Paste,
        C::Move(M::Down),
    ];
    check_play("|abc\ndef", &swap, Times::ToTheEnd, "bca\nefd", 2);
}

#[test]
fn random_macros_end() {
    let commands = [
        C::Move(M::Down),
        C::Move(M::Up),
        C::Move(M::Right),
        C::Move(M::WordLeft),
        C::Move(M::LineEnd),
        C::Move(M::RowStart),
        C::Move(M::ParagraphDown),
        C::Move(M::NextBookmark),
        C::Extend(M::Down),
        C::Extend(M::WordRight),
        C::FindNext(Query::text("a")),
        C::FindPrevious(Query::text("b")),
        C::SelectLine,
        C::DeleteLines,
        C::JoinLines,
        C::DuplicateLines,
        C::MoveLinesDown,
        C::AddCaretBelow,
        C::ToggleBookmark,
        C::NewLine,
        C::Cut,
        C::Paste,
        C::Undo,
        C::Redo,
        C::Delete(M::Left),
        C::Delete(M::Right),
        typed("x"),
        typed("a"),
    ];
    let mut rng = Rng::new(9);
    for _ in 0..3000 {
        let source: String = (0..rng.below(30))
            .map(|_| *rng.pick(&["a", "b", " ", "\n", "ab\n", "\n\n"]))
            .collect();
        let mut bench = Bench::in_language("markdown", &source);
        let caret = rng.below(source.len() + 1);
        bench.editor.select(
            &mut bench.document,
            Selections::single(Selection::caret(caret)),
        );
        let list: Vec<Command> = (0..1 + rng.below(6))
            .map(|_| rng.pick(&commands).clone())
            .collect();
        let played = bench.play(&list, Times::ToTheEnd);
        // Every round leaves less of the text.
        assert!(played.times <= source.len() + 1, "{source:?} {list:?}");
        while bench.document.can_undo() {
            bench.run(C::Undo);
        }
        assert_eq!(bench.document.text().to_string(), source, "{list:?}");
    }
}

/// Any command in any order: nothing may panic, selections stay inside the
/// text, and undoing everything leads back to the start.
#[test]
fn random_commands_hold_together() {
    use LineOperation as L;
    use Motion as M;
    let sort = Sort {
        key: SortKey::Natural,
        descending: true,
    };
    let commands = vec![
        Command::Type("(".into()),
        Command::Type(")".into()),
        Command::Type("\"".into()),
        Command::Type("é".into()),
        Command::Type("}".into()),
        Command::Insert("a\r\nb".into()),
        Command::NewLine,
        Command::NewLineAbove,
        Command::NewLineBelow,
        Command::Tab,
        Command::Indent,
        Command::Outdent,
        Command::Delete(M::Left),
        Command::Delete(M::Right),
        Command::Delete(M::WordLeft),
        Command::Delete(M::LineStart),
        Command::Delete(M::LineEnd),
        Command::Delete(M::RowStart),
        Command::Transpose,
        Command::Cut,
        Command::Copy,
        Command::CopyAppend,
        Command::Paste,
        Command::PastePlain,
        Command::Undo,
        Command::Redo,
        Command::Move(M::Left),
        Command::Move(M::Right),
        Command::Move(M::Up),
        Command::Move(M::Down),
        Command::Move(M::PageDown),
        Command::Move(M::WordRight),
        Command::Move(M::ParagraphUp),
        Command::Move(M::DocumentEnd),
        Command::Move(M::MatchingBracket),
        Command::Move(M::NextBookmark),
        Command::Move(M::NextChange),
        Command::Extend(M::Right),
        Command::Extend(M::Down),
        Command::Extend(M::WordLeft),
        Command::Extend(M::RowStart),
        Command::SelectAll,
        Command::SelectLine,
        Command::SelectParagraph,
        Command::SelectBrackets,
        Command::Expand,
        Command::Shrink,
        Command::SwapEnds,
        Command::Cancel,
        Command::AddCaretAbove,
        Command::AddCaretBelow,
        Command::SelectNext,
        Command::SelectPrevious,
        Command::SkipNext,
        Command::SelectAllOccurrences,
        Command::RemoveLastCaret,
        Command::SplitIntoLines,
        Command::SelectMatches(Query::text("a")),
        Command::SplitSelections(Query::text(" ")),
        Command::AlignCarets,
        Command::Arrange(Arrangement::RotateForward),
        Command::InsertSequence(Sequence::default()),
        Command::DuplicateLines,
        Command::DeleteLines,
        Command::MoveLinesUp,
        Command::MoveLinesDown,
        Command::JoinLines,
        Command::Lines(L::Sort(sort)),
        Command::Lines(L::Reverse),
        Command::Lines(L::Shuffle),
        Command::Lines(L::RemoveDuplicates),
        Command::Lines(L::CollapseEmpty),
        Command::Lines(L::Trim(Blanks::Both)),
        Command::Lines(L::TabsToSpaces {
            leading_only: false,
        }),
        Command::Lines(L::Wrap(Some(6))),
        Command::ConvertLineEndings(LineEnding::CrLf),
        Command::ConvertLineEndings(LineEnding::Cr),
        Command::ChangeCase(Case::Invert),
        Command::ToggleLineComment,
        Command::ToggleBlockComment,
        Command::FindNext(Query::regex("^|a")),
        Command::FindPrevious(Query::text("b")),
        Command::ReplaceAll {
            query: Query::regex("[ab]?$"),
            with: "\n$0".into(),
            preserve_case: false,
            in_selection: false,
        },
        Command::MatchingLines {
            query: Query::text("x"),
            action: LineAction::Cut,
        },
        Command::ToggleBookmark,
        Command::BookmarkedLines(LineAction::Remove),
        Command::ToggleMark(1),
        Command::Fold,
        Command::ToggleFold,
        Command::FoldAll,
        Command::UnfoldAll,
        Command::FoldLevel(1),
        Command::RevertChange,
    ];
    let pieces = [
        "fn a() {\n",
        "}\n",
        "    b\n",
        "x",
        " ",
        "\t",
        "(",
        "]",
        "\"",
        "\r\n",
        "\r",
        "日本",
        "// c\n",
    ];
    let mut rng = Rng::new(3);
    for round in 0..120 {
        let source: String = (0..rng.below(40)).map(|_| *rng.pick(&pieces)).collect();
        let mut bench = Bench::in_language(["rust", "python", "markdown"][round % 3], &source);
        let start = bench.document.text().clone();
        if round % 2 == 0 {
            let text = bench.document.text().clone();
            bench
                .editor
                .display_mut()
                .configure(&text, None, 4, Some(7.0), WrapIndent::Aligned);
        }
        let mut log = Vec::new();
        for _ in 0..60 {
            if rng.below(12) == 0 {
                let text = bench.document.text().clone();
                let shown: Vec<_> = (0..text.line_count())
                    .filter(|_| rng.below(2) == 0)
                    .map(|line| line..line + 1)
                    .collect();
                let filter = (rng.below(2) == 0).then_some(&shown[..]);
                bench.editor.sync(&bench.document);
                bench.editor.display_mut().set_filter(&text, filter);
            }
            if rng.below(12) == 0 {
                let rows = bench.editor.display().row_count();
                let corner = |rng: &mut Rng| (rng.below(rows), rng.below(9) as f64);
                let (from, to) = (corner(&mut rng), corner(&mut rng));
                bench.editor.select_column(&mut bench.document, from, to);
            }
            let command = rng.pick(&commands).clone();
            log.push(command.clone());
            bench.run(command);
            let text = bench.document.text();
            assert_eq!(
                bench.document.line_endings(),
                text.line_endings(),
                "{log:?}"
            );
            if text.len() > 4000 {
                break;
            }
            for selection in bench.editor.selections().iter() {
                for offset in [selection.anchor, selection.head] {
                    assert!(offset <= text.len(), "{log:?}");
                    assert!(text.is_char_boundary(offset), "{log:?}");
                }
            }
            let rows: usize = bench.editor.display().row_count();
            assert!(rows > 0);
        }
        while bench.document.can_undo() {
            bench.run(Command::Undo);
        }
        assert_eq!(bench.document.text(), &start, "round {round}: {log:?}");
    }
}

#[test]
fn what_is_selected_can_be_folded() {
    let mut bench = Bench::new("a\nb\n«c\nd\ne\n»f\ng {\n  h\n}\ni");
    bench.run(Command::Fold);
    // The line with the end of the selection at its start is not a part of it.
    assert_eq!(bench.show(), "a\nb\nc|\nd\ne\nf\ng {\n  h\n}\ni");
    let fold = Fold { first: 2, last: 4 };
    assert_eq!(bench.editor.display().fold_at(2), Some(fold));
    assert_eq!(bench.editor.display().row_count(), 8);
    // It moves along with what is written above it.
    bench.run(Command::Move(Motion::DocumentStart));
    bench.run(Command::NewLine);
    let fold = Fold { first: 3, last: 5 };
    assert_eq!(bench.editor.display().fold_at(3), Some(fold));
    bench.run(Command::Move(Motion::DocumentEnd));
    bench.run(Command::FoldAll);
    assert_eq!(bench.editor.display().row_count(), 8);
    // Everything in the selection opens.
    bench.run(Command::SelectAll);
    bench.run(Command::Unfold);
    assert_eq!(bench.editor.display().row_count(), 11);
    assert!(bench.show().starts_with('«'));
    bench.run(Command::ToggleFold);
    assert_eq!(bench.editor.display().row_count(), 1);
    assert!(bench.show().starts_with("|\na\nb"));
    bench.run(Command::ToggleFold);
    assert_eq!(bench.editor.display().row_count(), 11);
}
