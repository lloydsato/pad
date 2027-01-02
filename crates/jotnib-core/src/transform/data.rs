//! Laying out JSON and XML.
//!
//! Both work on the text itself rather than on a parsed value, so numbers keep
//! every digit, keys keep their order, and comments survive.

/// Reads JSON and writes it back out, checking it on the way.
struct Json<'a> {
    text: &'a str,
    at: usize,
    out: String,
    /// One level of indentation, or `None` for everything on one line.
    indent: Option<&'a str>,
    depth: usize,
    /// Nothing else fits on this line, as it would be part of the comment.
    ends_with_comment: bool,
}

/// Deeper than this is a mistake or an attack.
const DEPTH_LIMIT: usize = 500;

pub fn format_json(text: &str, indent: &str) -> Result<String, String> {
    write_json(text, Some(indent))
}

pub fn minify_json(text: &str) -> Result<String, String> {
    write_json(text, None)
}

fn write_json(text: &str, indent: Option<&str>) -> Result<String, String> {
    let mut json = Json {
        text,
        at: 0,
        out: String::with_capacity(text.len() * 2),
        indent,
        depth: 0,
        ends_with_comment: false,
    };
    json.skip_blank()?;
    if json.at == text.len() {
        return Err("There is no JSON here".to_owned());
    }
    // One value is JSON; several, one per line, is how logs are written.
    let mut is_first = true;
    while json.at < text.len() {
        if !is_first {
            json.out.push('\n');
            json.ends_with_comment = false;
        }
        is_first = false;
        json.value()?;
        json.skip_blank()?;
    }
    if text.ends_with('\n') {
        json.out.push('\n');
    }
    Ok(json.out)
}

impl Json<'_> {
    fn error<T>(&self, message: &str) -> Result<T, String> {
        let before = &self.text[..self.at];
        let line = before.matches('\n').count() + 1;
        let column = before.rsplit('\n').next().unwrap_or("").chars().count() + 1;
        Err(format!("Line {line}, column {column}: {message}"))
    }

    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    fn break_line(&mut self) {
        self.ends_with_comment = false;
        if let Some(indent) = self.indent {
            self.out.push('\n');
            for _ in 0..self.depth {
                self.out.push_str(indent);
            }
        }
    }

    fn write(&mut self, part: &str) {
        if self.ends_with_comment {
            self.break_line();
        }
        self.out.push_str(part);
    }

    /// Skips spaces and copies comments.
    fn skip_blank(&mut self) -> Result<(), String> {
        let text = self.text;
        // A comment stands on a line of its own if it did before.
        let mut own_line = false;
        loop {
            let rest = &text[self.at..];
            let after = rest.trim_start_matches([' ', '\t', '\r', '\n', '\u{feff}']);
            let blank = &rest[..rest.len() - after.len()];
            own_line |= blank.contains(['\n', '\r']);
            self.at += blank.len();
            let (comment, is_line) = if after.starts_with("//") {
                let end = after.find(['\n', '\r']).unwrap_or(after.len());
                (after[..end].trim_end(), true)
            } else if let Some(inside) = after.strip_prefix("/*") {
                let Some(end) = inside.find("*/") else {
                    return self.error("this comment is never closed");
                };
                (&after[..end + 4], false)
            } else {
                return Ok(());
            };
            self.at += comment.len();
            if self.indent.is_none() {
                continue;
            }
            let is_first = self.out.is_empty();
            if !is_first && (own_line || self.ends_with_comment) {
                self.break_line();
            } else if !is_first {
                self.out.push(' ');
            }
            self.out.push_str(comment);
            self.ends_with_comment = is_line || is_first;
        }
    }

    fn value(&mut self) -> Result<(), String> {
        match self.peek() {
            None => self.error("the text ends where a value should be"),
            Some(b'{') => self.group(b'}', true),
            Some(b'[') => self.group(b']', false),
            Some(b'"') => self.string(),
            Some(_) => {
                let rest = &self.text[self.at..];
                let end = rest
                    .find([
                        ',', ':', '{', '}', '[', ']', '"', ' ', '\t', '\n', '\r', '/',
                    ])
                    .unwrap_or(rest.len());
                let word = &rest[..end];
                let is_number = word
                    .strip_prefix('-')
                    .unwrap_or(word)
                    .starts_with(|c: char| c.is_ascii_digit())
                    && word.parse::<f64>().is_ok();
                if !is_number && !matches!(word, "true" | "false" | "null") {
                    return match word {
                        "" => self.error("there should be a value here"),
                        _ => self.error(&format!("“{word}” is not a JSON value")),
                    };
                }
                self.write(word);
                self.at += end;
                Ok(())
            }
        }
    }

    fn string(&mut self) -> Result<(), String> {
        let bytes = self.text.as_bytes();
        let mut end = self.at + 1;
        loop {
            match bytes.get(end) {
                Some(b'"') => break,
                Some(b'\\') => end += 2,
                Some(b'\n') | None => return self.error("this text is missing its closing quote"),
                Some(_) => end += 1,
            }
        }
        self.write(&self.text[self.at..=end]);
        self.at = end + 1;
        Ok(())
    }

    fn group(&mut self, close: u8, has_keys: bool) -> Result<(), String> {
        let start = self.at;
        self.write(&self.text[start..start + 1]);
        self.at += 1;
        self.depth += 1;
        if self.depth > DEPTH_LIMIT {
            return self.error("this is nested too deeply");
        }
        let empty_length = self.out.len();
        self.skip_blank()?;
        loop {
            match self.peek() {
                Some(byte) if byte == close => break,
                None => {
                    self.at = start;
                    return self.error("this bracket is never closed");
                }
                _ => {}
            }
            self.break_line();
            if has_keys {
                if self.peek() != Some(b'"') {
                    return self.error("there should be a name in quotes here");
                }
                self.string()?;
                self.skip_blank()?;
                if self.peek() != Some(b':') {
                    return self.error("there should be a colon here");
                }
                self.at += 1;
                self.write(":");
                self.skip_blank()?;
                if self.indent.is_some() && !self.ends_with_comment {
                    self.out.push(' ');
                }
            }
            self.value()?;
            let end = self.out.len();
            self.skip_blank()?;
            match self.peek() {
                Some(b',') => {
                    self.at += 1;
                    self.skip_blank()?;
                    // A comma before the closing bracket is not JSON, but it is
                    // clear enough what was meant. Others belong to the value,
                    // before any comment.
                    if self.peek() != Some(close) {
                        self.out.insert(end, ',');
                    }
                }
                Some(byte) if byte == close => {}
                None => {
                    self.at = start;
                    return self.error("this bracket is never closed");
                }
                Some(_) => return self.error("there should be a comma here"),
            }
        }
        self.at += 1;
        self.depth -= 1;
        if self.out.len() > empty_length {
            self.break_line();
        }
        self.out.push(close as char);
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Xml<'a> {
    Open(&'a str),
    Close(&'a str),
    /// `<br/>`, comments, declarations and the like.
    Single(&'a str),
    Text(&'a str),
}

/// Elements whose text means something exactly as it is.
const VERBATIM: [&str; 4] = ["pre", "textarea", "script", "style"];

fn read_xml(text: &str) -> Result<Vec<Xml<'_>>, String> {
    let mut parts = Vec::new();
    let mut at = 0;
    let error = |at: usize, message: &str| {
        let line = text[..at].matches('\n').count() + 1;
        Err(format!("Line {line}: {message}"))
    };
    while at < text.len() {
        let rest = &text[at..];
        if !rest.starts_with('<') {
            let end = rest.find('<').unwrap_or(rest.len());
            parts.push(Xml::Text(&rest[..end]));
            at += end;
            continue;
        }
        let until = |end: &str| rest.find(end).map(|found| found + end.len());
        let (end, is_single) = if rest.starts_with("<!--") {
            (until("-->"), true)
        } else if rest.starts_with("<![CDATA[") {
            (until("]]>"), true)
        } else if rest.starts_with("<?") {
            (until("?>"), true)
        } else {
            // `>` may be written out inside an attribute, and a document type
            // can hold declarations of its own in square brackets.
            let mut quote = None;
            let mut nested = 0;
            let end = rest.bytes().position(|byte| {
                match (quote, byte) {
                    (Some(open), _) if open == byte => quote = None,
                    (Some(_), _) => {}
                    (None, b'"' | b'\'') => quote = Some(byte),
                    (None, b'[') => nested += 1,
                    (None, b']') => nested -= 1,
                    (None, b'>') => return nested <= 0,
                    _ => {}
                }
                false
            });
            (end.map(|end| end + 1), rest.starts_with("<!"))
        };
        let Some(end) = end else {
            return error(at, "this tag is never closed");
        };
        let tag = &rest[..end];
        at += end;
        if is_single || tag.ends_with("/>") {
            parts.push(if tag.starts_with("<![CDATA[") {
                Xml::Text(tag)
            } else {
                Xml::Single(tag)
            });
            continue;
        }
        if tag.starts_with("</") {
            parts.push(Xml::Close(tag));
            continue;
        }
        parts.push(Xml::Open(tag));
        let name = tag_name(tag).to_ascii_lowercase();
        if VERBATIM.contains(&name.as_str()) {
            let rest = &text[at..];
            let close = format!("</{name}");
            let end = (0..rest.len())
                .filter(|&at| rest.is_char_boundary(at))
                .find(|&at| {
                    rest.get(at..at + close.len())
                        .is_some_and(|found| found.eq_ignore_ascii_case(&close))
                });
            if let Some(end) = end.filter(|&end| end > 0) {
                parts.push(Xml::Text(&rest[..end]));
                at += end;
            }
        }
    }
    let mut open: Vec<&str> = Vec::new();
    for part in &parts {
        match part {
            Xml::Open(tag) => open.push(tag_name(tag)),
            Xml::Close(tag) => match open.pop() {
                Some(name) if name == tag_name(tag) => {}
                Some(name) => {
                    return Err(format!("<{name}> is closed by </{}>", tag_name(tag)));
                }
                None => return Err(format!("</{}> closes nothing", tag_name(tag))),
            },
            _ => {}
        }
    }
    match open.pop() {
        Some(name) => Err(format!("<{name}> is never closed")),
        None if parts.iter().all(|part| matches!(part, Xml::Text(_))) => {
            Err("There is no XML here".to_owned())
        }
        None => Ok(parts),
    }
}

fn tag_name(tag: &str) -> &str {
    tag.trim_start_matches(['<', '/'])
        .split(|c: char| c.is_whitespace() || matches!(c, '/' | '>'))
        .next()
        .unwrap_or("")
}

/// For each opening tag, whether its element directly holds text. Blank space
/// anywhere inside such an element is part of what it says.
fn holds_text(parts: &[Xml]) -> Vec<bool> {
    let mut holds = vec![false; parts.len()];
    let mut open = Vec::new();
    for (index, part) in parts.iter().enumerate() {
        match part {
            Xml::Open(_) => open.push(index),
            Xml::Close(_) => {
                open.pop();
            }
            Xml::Text(text) if !text.trim().is_empty() => {
                if let Some(&parent) = open.last() {
                    holds[parent] = true;
                }
            }
            _ => {}
        }
    }
    holds
}

/// Elements that hold any text of their own stay on one line, because adding
/// blank space there would change what they say.
pub fn format_xml(text: &str, indent: &str) -> Result<String, String> {
    let parts = read_xml(text)?;
    let inline = holds_text(&parts);

    let mut out = String::with_capacity(text.len() * 2);
    let mut depth = 0;
    // How many elements deep inside one that stays on its line.
    let mut inline_depth = 0;
    let mut previous_open = false;
    let new_line = |out: &mut String, depth: usize| {
        if !out.is_empty() {
            out.push('\n');
            out.push_str(&indent.repeat(depth));
        }
    };
    for (index, part) in parts.iter().enumerate() {
        match part {
            Xml::Text(text) if inline_depth > 0 => out.push_str(text),
            Xml::Text(text) => {
                let content = text.trim();
                let (before, after) = text.split_once(content).unwrap_or_default();
                // Blank lines are kept, but only one of several.
                let is_apart = |blank: &str| blank.matches('\n').count() > 1;
                if !content.is_empty() {
                    if is_apart(before) && !out.is_empty() {
                        out.push('\n');
                    }
                    new_line(&mut out, depth);
                    out.push_str(content);
                }
                if is_apart(after) && !out.is_empty() && index + 1 < parts.len() {
                    out.push('\n');
                }
                continue;
            }
            Xml::Single(tag) => {
                if inline_depth == 0 {
                    new_line(&mut out, depth);
                }
                out.push_str(tag);
            }
            Xml::Open(tag) => {
                if inline_depth == 0 {
                    new_line(&mut out, depth);
                }
                out.push_str(tag);
                depth += 1;
                if inline_depth > 0 || inline[index] {
                    inline_depth += 1;
                }
                previous_open = true;
                continue;
            }
            Xml::Close(tag) => {
                depth -= 1;
                if inline_depth > 0 {
                    inline_depth -= 1;
                } else if previous_open {
                    // Nothing inside: keep the two tags together.
                    let kept = out.trim_end_matches('\n').len();
                    out.truncate(kept);
                } else {
                    let kept = out.trim_end_matches('\n').len();
                    out.truncate(kept);
                    new_line(&mut out, depth);
                }
                out.push_str(tag);
            }
        }
        previous_open = false;
    }
    if text.ends_with('\n') {
        out.push('\n');
    }
    Ok(out)
}

pub fn minify_xml(text: &str) -> Result<String, String> {
    let parts = read_xml(text)?;
    let inline = holds_text(&parts);
    let mut out = String::with_capacity(text.len());
    let mut inline_depth = 0usize;
    for (index, part) in parts.iter().enumerate() {
        match part {
            Xml::Open(tag) => {
                out.push_str(tag);
                if inline_depth > 0 || inline[index] {
                    inline_depth += 1;
                }
            }
            Xml::Close(tag) => {
                out.push_str(tag);
                inline_depth = inline_depth.saturating_sub(1);
            }
            Xml::Single(tag) if tag.starts_with("<!--") => {}
            Xml::Single(tag) => out.push_str(tag),
            Xml::Text(text) if inline_depth > 0 => out.push_str(text),
            Xml::Text(text) => out.push_str(text.trim()),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Rng;

    #[test]
    fn json_is_laid_out_without_touching_its_values() {
        let source = r#"{"id":12345678901234567890,"n":1.10,"list":[1,[],{}],"s":"a, {b}\" c"}"#;
        let pretty = format_json(source, "  ").unwrap();
        assert_eq!(
            pretty,
            "{\n  \"id\": 12345678901234567890,\n  \"n\": 1.10,\n  \"list\": [\n    1,\n    [],\n    {}\n  ],\n  \"s\": \"a, {b}\\\" c\"\n}"
        );
        assert_eq!(format_json(&pretty, "  ").unwrap(), pretty);
        assert_eq!(minify_json(&pretty).unwrap(), source);
    }

    #[test]
    fn json_keeps_comments_and_forgives_a_last_comma() {
        let source = "{\n// first\n\"a\": 1, // one\n/* two */ \"b\": [1,2,],\n}\n";
        let pretty = format_json(source, "  ").unwrap();
        assert_eq!(
            pretty,
            "{\n  // first\n  \"a\": 1, // one\n  /* two */\n  \"b\": [\n    1,\n    2\n  ]\n}\n"
        );
        assert_eq!(format_json(&pretty, "  ").unwrap(), pretty);
        assert_eq!(minify_json(source).unwrap(), "{\"a\":1,\"b\":[1,2]}\n");

        let source = "/* zero */ 1// one\n// two, \n[2// a\n, /*/ three, */]\n";
        let pretty = format_json(source, "  ").unwrap();
        assert_eq!(
            pretty,
            "/* zero */\n1 // one\n// two,\n[\n  2 // a\n  /*/ three, */\n]\n"
        );
        assert_eq!(format_json(&pretty, "  ").unwrap(), pretty);
        assert_eq!(
            format_json("[1]\n/* two", "  ").unwrap_err(),
            "Line 2, column 1: this comment is never closed"
        );
        assert_eq!(
            format_json("{\"a\":1}\n{\"a\":2}\n", "")
                .unwrap()
                .lines()
                .count(),
            6
        );
    }

    /// Writes some JSON with comments and blanks wherever there can be any, and
    /// the same without them.
    fn any_json(rng: &mut Rng, depth: usize, odd: &mut String, plain: &mut String) {
        fn gap(rng: &mut Rng, odd: &mut String) {
            let gaps = [
                "",
                "",
                "",
                " ",
                "\n",
                "\r\n",
                "// a, }\n",
                "/* b: */",
                "/*/ c ]\n*/",
                "  // \n",
            ];
            odd.push_str(rng.pick(&gaps));
        }
        gap(rng, odd);
        let kind = rng.below(if depth < 4 { 6 } else { 3 });
        if kind < 3 {
            let values = [
                "1.10",
                "-2e9",
                "true",
                "null",
                "\"\"",
                "\"// é\\\"\"",
                "\"/* \"",
                "{}",
            ];
            let value = *rng.pick(&values);
            odd.push_str(value);
            plain.push_str(value);
            gap(rng, odd);
            return;
        }
        let (open, close) = if kind < 5 { ('{', '}') } else { ('[', ']') };
        for text in [&mut *odd, &mut *plain] {
            text.push(open);
        }
        let count = rng.below(4);
        for index in 0..count {
            if open == '{' {
                gap(rng, odd);
                odd.push_str("\"k\"");
                gap(rng, odd);
                odd.push(':');
                plain.push_str("\"k\":");
            }
            any_json(rng, depth + 1, odd, plain);
            if index + 1 < count {
                odd.push(',');
                plain.push(',');
            } else if rng.below(4) == 0 {
                odd.push(',');
            }
        }
        gap(rng, odd);
        odd.push(close);
        plain.push(close);
        gap(rng, odd);
    }

    #[test]
    fn json_means_the_same_with_comments_anywhere() {
        let mut rng = Rng::new(21);
        for _ in 0..500 {
            let (mut odd, mut plain) = (String::new(), String::new());
            any_json(&mut rng, 0, &mut odd, &mut plain);
            println!("{odd:?}");
            serde_json::from_str::<serde_json::Value>(&plain).unwrap();
            assert_eq!(minify_json(&odd).unwrap().trim_end(), plain);
            let pretty = format_json(&odd, "  ").unwrap();
            assert_eq!(format_json(&pretty, "  ").unwrap(), pretty);
            assert_eq!(minify_json(&pretty).unwrap().trim_end(), plain);
            for comment in ["// a, }", "/* b: */", "/*/ c ]\n*/"] {
                let count = |text: &str| text.matches(comment).count();
                assert_eq!(count(&pretty), count(&odd));
            }
            assert!(!pretty.contains(" \n"), "{pretty:?}");
        }
    }

    #[test]
    fn json_mistakes_say_where_they_are() {
        let message = |text: &str| format_json(text, "  ").unwrap_err();
        assert_eq!(
            message("{\"a\" 1}"),
            "Line 1, column 6: there should be a colon here"
        );
        assert_eq!(
            message("[1\n 2]"),
            "Line 2, column 2: there should be a comma here"
        );
        assert_eq!(
            message("[nope]"),
            "Line 1, column 2: “nope” is not a JSON value"
        );
        assert_eq!(
            message("{\"a\": [1}"),
            "Line 1, column 9: there should be a comma here"
        );
        assert_eq!(
            message("[1"),
            "Line 1, column 1: this bracket is never closed"
        );
        assert_eq!(
            message("[\"a]"),
            "Line 1, column 2: this text is missing its closing quote"
        );
        assert_eq!(message("  "), "There is no JSON here");
        assert!(message(&"[".repeat(10_000)).contains("nested too deeply"));
    }

    #[test]
    fn xml_is_laid_out_without_changing_what_it_says() {
        let source = "<?xml version=\"1.0\"?><a x=\"1>0\"><!-- c --><b>text <i>in</i> line</b><c></c><d/>\n\n\n<e><f>1</f></e></a>";
        let pretty = format_xml(source, "  ").unwrap();
        assert_eq!(
            pretty,
            "<?xml version=\"1.0\"?>\n<a x=\"1>0\">\n  <!-- c -->\n  <b>text <i>in</i> line</b>\n  <c></c>\n  <d/>\n\n  <e>\n    <f>1</f>\n  </e>\n</a>"
        );
        assert_eq!(format_xml(&pretty, "  ").unwrap(), pretty);
        assert_eq!(
            minify_xml(&pretty).unwrap(),
            "<?xml version=\"1.0\"?><a x=\"1>0\"><b>text <i>in</i> line</b><c></c><d/><e><f>1</f></e></a>"
        );
        let verbatim = "<r><pre>\n  a <\n</pre></r>";
        assert_eq!(
            format_xml(verbatim, "  ").unwrap(),
            "<r>\n  <pre>\n  a <\n</pre>\n</r>"
        );
    }

    #[test]
    fn xml_mistakes_are_named() {
        let message = |text: &str| format_xml(text, "  ").unwrap_err();
        assert_eq!(message("<a><b></a>"), "<b> is closed by </a>");
        assert_eq!(message("<a>"), "<a> is never closed");
        assert_eq!(message("</a>"), "</a> closes nothing");
        assert_eq!(message("<a>\n<b"), "Line 2: this tag is never closed");
        assert_eq!(message("hello"), "There is no XML here");
    }
}
