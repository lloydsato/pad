//! Where a value is in a data file, such as `servers[2].name`.

use crate::text::Text;

/// The path of the value at a place, if the language is one for data.
pub fn path_at(text: &Text, offset: usize, language: &str) -> Option<String> {
    let path = match language {
        "json" | "jsonc" => json(&text.to_string(), offset),
        "yaml" => yaml(text, offset),
        "xml" | "html" | "svg" => return xml(&text.to_string(), offset),
        "toml" | "ini" | "properties" => keyed(text, offset, language == "toml"),
        _ => return None,
    };
    let path = written(&path);
    (!path.is_empty()).then_some(path)
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Step {
    Key(String),
    Index(usize),
}

/// The way JavaScript, Python and jq write it, more or less.
fn written(steps: &[Step]) -> String {
    let mut path = String::new();
    for step in steps {
        match step {
            Step::Index(index) => path.push_str(&format!("[{index}]")),
            Step::Key(key) => {
                let mut chars = key.chars();
                let is_plain = chars
                    .next()
                    .is_some_and(|c| c.is_alphabetic() || c == '_' || c == '$')
                    && chars.all(|c| c.is_alphanumeric() || "_-$".contains(c));
                if is_plain {
                    if !path.is_empty() {
                        path.push('.');
                    }
                    path.push_str(key);
                } else {
                    path.push_str(&format!("[{}]", serde_json::Value::from(key.as_str())));
                }
            }
        }
    }
    path
}

fn json(text: &str, offset: usize) -> Vec<Step> {
    enum Inside {
        /// The key that the next value belongs to.
        Object(Option<String>),
        Array(usize),
    }
    let bytes = text.as_bytes();
    let mut stack: Vec<Inside> = Vec::new();
    let mut expects_key = false;
    let mut at = 0;
    while at < bytes.len() && at <= offset {
        match bytes[at] {
            b'{' if at < offset => {
                stack.push(Inside::Object(None));
                expects_key = true;
            }
            b'[' if at < offset => {
                stack.push(Inside::Array(0));
                expects_key = false;
            }
            b'}' | b']' if at < offset => {
                stack.pop();
                expects_key = false;
            }
            b',' if at < offset => match stack.last_mut() {
                Some(Inside::Object(key)) => {
                    *key = None;
                    expects_key = true;
                }
                Some(Inside::Array(index)) => *index += 1,
                None => {}
            },
            b':' => expects_key = false,
            b'/' if bytes.get(at + 1) == Some(&b'/') => {
                at += memchr::memchr(b'\n', &bytes[at..]).unwrap_or(bytes.len() - at);
                continue;
            }
            b'/' if bytes.get(at + 1) == Some(&b'*') => {
                let end = memchr::memmem::find(&bytes[at..], b"*/");
                at += end.map_or(bytes.len() - at, |end| end + 2);
                continue;
            }
            b'"' => {
                let start = at;
                at += 1;
                while at < bytes.len() && bytes[at] != b'"' && bytes[at] != b'\n' {
                    at += if bytes[at] == b'\\' { 2 } else { 1 };
                }
                at = (at + 1).min(bytes.len());
                if expects_key && let Some(Inside::Object(key)) = stack.last_mut() {
                    let quoted = &text[start..text.floor_char_boundary(at)];
                    let name = serde_json::from_str::<String>(quoted)
                        .unwrap_or_else(|_| quoted.trim_matches('"').to_owned());
                    *key = Some(name);
                }
                continue;
            }
            _ => {}
        }
        at += 1;
    }
    stack
        .into_iter()
        .filter_map(|inside| match inside {
            Inside::Object(key) => key.map(Step::Key),
            Inside::Array(index) => Some(Step::Index(index)),
        })
        .collect()
}

fn yaml(text: &Text, offset: usize) -> Vec<Step> {
    /// A line's indentation, and whether it starts a list entry.
    fn shape(line: &str) -> Option<(usize, bool, &str)> {
        let content = line.trim_start();
        if content.is_empty() || content.starts_with('#') {
            return None;
        }
        let indent = line.len() - content.len();
        let is_entry = content == "-" || content.starts_with("- ");
        Some((indent, is_entry, content))
    }
    fn key(content: &str) -> Option<String> {
        let content = content.trim_start();
        if let Some(rest) = content.strip_prefix('"') {
            return rest.split_once('"').map(|(key, _)| key.to_owned());
        }
        if let Some(rest) = content.strip_prefix('\'') {
            return rest.split_once('\'').map(|(key, _)| key.to_owned());
        }
        let end = content
            .find(": ")
            .or_else(|| content.trim_end().strip_suffix(':').map(str::len))?;
        let key = content[..end].trim();
        (!key.is_empty() && !key.starts_with(['{', '[', '#'])).then(|| key.to_owned())
    }

    let mut line = text.line_of(offset);
    while line > 0 && shape(&text.line(line)).is_none() {
        line -= 1;
    }
    let mut steps = Vec::new();
    // Everything found from here up has to be further left than this.
    let mut limit = usize::MAX;
    loop {
        let content = text.line(line);
        if content.starts_with("---") {
            break;
        }
        if let Some((indent, is_entry, rest)) = shape(&content) {
            if is_entry && indent < limit {
                // `- name: x` is an entry with a mapping inside of it.
                let inner = rest[1..].trim_start();
                let column = indent + rest.len() - inner.len();
                if column < limit
                    && let Some(key) = key(inner)
                {
                    steps.push(Step::Key(key));
                }
                let mut index = 0;
                for above in (0..line).rev() {
                    let content = text.line(above);
                    match shape(&content) {
                        Some((other, true, _)) if other == indent => index += 1,
                        Some((other, _, _)) if other <= indent => break,
                        _ if content.starts_with("---") => break,
                        _ => {}
                    }
                }
                steps.push(Step::Index(index));
                // A list may stand right below its key, without indentation.
                limit = indent + 1;
                // Skips the entries before this one.
                while line > 0 {
                    let content = text.line(line - 1);
                    match shape(&content) {
                        Some((other, true, _)) if other == indent => {}
                        Some((other, _, _)) if other <= indent => break,
                        _ if content.starts_with("---") => break,
                        _ => {}
                    }
                    line -= 1;
                }
            } else if !is_entry
                && indent < limit
                && let Some(key) = key(rest)
            {
                steps.push(Step::Key(key));
                limit = indent;
            }
        }
        if line == 0 || limit == 0 {
            break;
        }
        line -= 1;
    }
    steps.reverse();
    steps
}

/// `/catalog/book[2]/title`, as XPath has it.
fn xml(text: &str, offset: usize) -> Option<String> {
    // Names of open elements, each with how often names occurred inside it.
    struct Open {
        name: String,
        number: usize,
        inside: Vec<(String, usize)>,
    }
    let mut stack = vec![Open {
        name: String::new(),
        number: 1,
        inside: Vec::new(),
    }];
    let mut rest = 0;
    while let Some(start) = memchr::memchr(b'<', &text.as_bytes()[rest..]).map(|at| at + rest) {
        if start > offset {
            break;
        }
        let tag = &text[start..];
        let skip = [
            ("<!--", "-->"),
            ("<![CDATA[", "]]>"),
            ("<?", "?>"),
            ("<!", ">"),
        ]
        .iter()
        .find(|(open, _)| tag.starts_with(open));
        if let Some((_, close)) = skip {
            rest = start + tag.find(close).map_or(tag.len(), |at| at + close.len());
            continue;
        }
        let end = start + tag.find('>').map_or(tag.len(), |at| at + 1);
        let inner = text[start + 1..end].trim_end_matches('>');
        rest = end;
        if inner.starts_with('/') {
            // The closing tag still belongs to its element.
            if end > offset {
                break;
            }
            if stack.len() > 1 {
                stack.pop();
            }
            continue;
        }
        let name: String = inner
            .chars()
            .take_while(|c| !c.is_whitespace() && *c != '/')
            .collect();
        if name.is_empty() {
            continue;
        }
        let parent = stack.last_mut().expect("the document itself stays");
        let number = match parent.inside.iter_mut().find(|(known, _)| *known == name) {
            Some((_, count)) => {
                *count += 1;
                *count
            }
            None => {
                parent.inside.push((name.clone(), 1));
                1
            }
        };
        let is_closed = inner.ends_with('/');
        if !is_closed || end > offset {
            stack.push(Open {
                name,
                number,
                inside: Vec::new(),
            });
        }
        if end > offset {
            break;
        }
    }
    let path: String = stack[1..]
        .iter()
        .map(|open| match open.number {
            1 => format!("/{}", open.name),
            number => format!("/{}[{number}]", open.name),
        })
        .collect();
    (!path.is_empty()).then_some(path)
}

/// Files of `key = value` lines below `[section]` headings.
fn keyed(text: &Text, offset: usize, is_toml: bool) -> Vec<Step> {
    let line = text.line_of(offset);
    let split = |name: &str| -> Vec<Step> {
        if !is_toml {
            return vec![Step::Key(name.trim().to_owned())];
        }
        let mut parts = Vec::new();
        let (mut part, mut quote) = (String::new(), None);
        for c in name.chars() {
            match quote {
                Some(open) if c == open => quote = None,
                Some(_) => part.push(c),
                None if c == '"' || c == '\'' => quote = Some(c),
                None if c == '.' => parts.push(std::mem::take(&mut part).trim().to_owned()),
                None => part.push(c),
            }
        }
        parts.push(part.trim().to_owned());
        parts.into_iter().map(Step::Key).collect()
    };
    let heading = |content: &str| -> Option<(String, bool)> {
        let content = content.trim();
        let content = content.split(" #").next().unwrap_or(content).trim_end();
        if is_toml && let Some(rest) = content.strip_prefix("[[") {
            return rest.strip_suffix("]]").map(|name| (name.to_owned(), true));
        }
        let name = content.strip_prefix('[')?.strip_suffix(']')?;
        Some((name.to_owned(), false))
    };
    let mut steps = Vec::new();
    for above in (0..=line).rev() {
        let content = text.line(above);
        let Some((name, is_list)) = heading(&content) else {
            continue;
        };
        steps.extend(split(&name));
        if is_list {
            let earlier = (0..above)
                .filter(|&line| heading(&text.line(line)).as_ref() == Some(&(name.clone(), true)))
                .count();
            steps.push(Step::Index(earlier));
        }
        break;
    }
    let content = text.line(line);
    if heading(&content).is_none()
        && !content.trim_start().starts_with(['#', ';', '!'])
        && let Some(at) = content.find(if is_toml { &['='][..] } else { &['=', ':'][..] })
    {
        steps.extend(split(&content[..at]));
    }
    steps
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The path at the `|` in the text.
    fn path(language: &str, marked: &str) -> String {
        let offset = marked.find('|').expect("a mark");
        let text = Text::from(marked.replacen('|', "", 1));
        path_at(&text, offset, language).unwrap_or_default()
    }

    #[test]
    fn in_json() {
        let json = r#"{"users": [{"name": "Ann"}, {"name": "B|o", "tags": ["x", "y"]}], "n": 1}"#;
        assert_eq!(path("json", json), "users[1].name");
        assert_eq!(
            path("json", r#"{"a": {"b c": [1, 2, |3]}}"#),
            r#"a["b c"][2]"#
        );
        assert_eq!(path("json", r#"{"a": 1, "b|": 2}"#), "b");
        assert_eq!(path("json", r#"[{}, {"x": [[], [|]]}]"#), "[1].x[1][0]");
        assert_eq!(path("json", r#"{"a": "},{", "b": "\"", "c": |null}"#), "c");
        assert_eq!(
            path("jsonc", "{ // \"no\": [\n /* [ */ \"yes\": | true}"),
            "yes"
        );
        assert_eq!(path("json", "|"), "");
        assert_eq!(path("json", "{}  |"), "");
    }

    #[test]
    fn in_yaml() {
        let yaml = "servers:\n  - name: one\n    ports: [1]\n  - name: two\n    ports:\n      - 80\n      - 4|43\nother: x\n";
        assert_eq!(path("yaml", yaml), "servers[1].ports[1]");
        assert_eq!(path("yaml", "a:\n  b:\n    c: d|\n"), "a.b.c");
        // Lists at the same indentation as their key.
        assert_eq!(path("yaml", "list:\n- x\n- y: 1\n  z: |2\n"), "list[1].z");
        assert_eq!(path("yaml", "a: 1\n---\nb:\n  c: |\n"), "b.c");
        assert_eq!(
            path("yaml", "\"odd key\":\n  url: http://x|\n"),
            "[\"odd key\"].url"
        );
        // On a comment or an empty line, it is what stands above that counts.
        assert_eq!(path("yaml", "a:\n  x: 1\n  # no|te\n\n  b: 1"), "a.x");
    }

    #[test]
    fn in_xml() {
        let xml = "<?xml version='1.0'?><shop><!-- <no> --><book/><book id='1'><title>T|</title></book></shop>";
        assert_eq!(path("xml", xml), "/shop/book[2]/title");
        assert_eq!(path("xml", "<a><b/><c at='|'/></a>"), "/a/c");
        assert_eq!(path("xml", "<a><b></b>|</a>"), "/a");
        assert_eq!(path("xml", "|text"), "");
    }

    #[test]
    fn in_toml_and_ini() {
        assert_eq!(path("toml", "[package]\nname = \"|x\"\n"), "package.name");
        assert_eq!(
            path("toml", "[[bin]]\nname = 1\n[[bin]]\nname = |2\n"),
            "bin[1].name"
        );
        assert_eq!(path("toml", "[a.\"b.c\"]\nd.e = |1"), "a[\"b.c\"].d.e");
        assert_eq!(path("ini", "[Main Part]\nkey=|1\n"), "[\"Main Part\"].key");
        assert_eq!(path("properties", "a=|1"), "a");
    }

    #[test]
    fn nothing_elsewhere() {
        assert_eq!(path("rust", "let a = |1;"), "");
    }

    #[test]
    fn never_fails_on_broken_input() {
        let pieces = [
            "{", "}", "[", "]", "\"", ":", ",", "- ", "\n", "  ", "a", "<", ">", "/", "é", "#", "=",
        ];
        let mut rng = crate::testing::Rng::new(7);
        for _ in 0..3000 {
            let text: String = (0..rng.below(24)).map(|_| *rng.pick(&pieces)).collect();
            let text = Text::from(text);
            let offset = text.clip(rng.below(text.len() + 1), crate::Bias::Left);
            for language in ["json", "yaml", "xml", "toml", "ini"] {
                let _ = path_at(&text, offset, language);
            }
        }
    }
}
