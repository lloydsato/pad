//! Writing a document as a web page, with its colours.

use std::{fmt::Write, sync::Arc};

use crate::{
    syntax::{Highlighter, Language, Registry, Style},
    text::Text,
    theme::Theme,
};

#[derive(Clone, Copy, Debug)]
pub struct Options<'a> {
    pub title: &'a str,
    pub tab_size: usize,
    pub line_numbers: bool,
    /// Opens the print dialog as soon as the page is there.
    pub print: bool,
}

/// A complete page that needs nothing else.
pub fn html(
    registry: &Arc<Registry>,
    language: &Arc<Language>,
    text: &Text,
    theme: &Theme,
    options: &Options,
) -> String {
    let mut highlighter = Highlighter::new(registry.clone(), language.clone(), text);
    let colors = &theme.colors;
    let mut page = String::with_capacity(text.len() * 3 + 2048);
    let _ = write!(
        page,
        "<!doctype html>\n<html>\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width\">\n<title>{}</title>\n<style>\n\
         body {{ margin: 24px; background: {}; color: {}; }}\n\
         pre {{ margin: 0; font: 13px/1.5 \"JetBrains Mono\", ui-monospace, Menlo, Consolas, monospace; \
         tab-size: {}; white-space: pre-wrap; overflow-wrap: anywhere; }}\n",
        escaped(options.title),
        colors.sheet,
        colors.ink,
        options.tab_size,
    );
    if options.line_numbers {
        let digits = text.line_count().to_string().len();
        let _ = write!(
            page,
            "pre {{ counter-reset: line; }}\n\
             .l {{ display: block; min-height: 1.5em; padding-left: {}ch; text-indent: -{}ch; }}\n\
             .l::before {{ counter-increment: line; content: counter(line); display: inline-block; \
             width: {digits}ch; margin-right: 3ch; text-align: right; text-indent: 0; color: {}; \
             user-select: none; }}\n",
            digits + 3,
            digits + 3,
            colors.ink_faint,
        );
    } else {
        page.push_str(".l { display: block; min-height: 1.5em; }\n");
    }
    for &style in Style::ALL {
        let look = theme.look(style);
        if style == Style::Text {
            continue;
        }
        let _ = write!(page, ".{} {{", class(style));
        if let Some(color) = look.color {
            let _ = write!(page, " color: {color};");
        }
        if look.bold {
            page.push_str(" font-weight: bold;");
        }
        if look.italic {
            page.push_str(" font-style: italic;");
        }
        if look.underline {
            page.push_str(" text-decoration: underline;");
        }
        page.push_str(" }\n");
    }
    page.push_str(
        "@media print { body { margin: 0; background: none; } pre { font-size: 9pt; } }\n",
    );
    page.push_str("</style>\n</head>\n<body>\n<pre>");
    for line in 0..text.line_count() {
        let content = text.line(line);
        page.push_str("<span class=\"l\">");
        let mut at = 0;
        for token in highlighter.tokens(text, line).iter() {
            let (start, end) = (token.start as usize, token.end as usize);
            if start > at {
                page.push_str(&escaped(&content[at..start]));
            }
            let piece = escaped(&content[start..end]);
            if token.style == Style::Text {
                page.push_str(&piece);
            } else {
                let _ = write!(
                    page,
                    "<span class=\"{}\">{piece}</span>",
                    class(token.style)
                );
            }
            at = end;
        }
        page.push_str(&escaped(&content[at..]));
        page.push_str("</span>");
    }
    page.push_str("</pre>\n");
    if options.print {
        page.push_str("<script>addEventListener(\"load\", () => print())</script>\n");
    }
    page.push_str("</body>\n</html>\n");
    page
}

fn class(style: Style) -> String {
    style.name().replace('.', "-")
}

fn escaped(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => result.push_str("&amp;"),
            '<' => result.push_str("&lt;"),
            '>' => result.push_str("&gt;"),
            '"' => result.push_str("&quot;"),
            c => result.push(c),
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Themes;

    #[test]
    fn pages_keep_the_text_and_cannot_run_it() {
        let registry = Registry::builtin();
        let rust = registry.by_name("rust").unwrap();
        let text = Text::from("fn a() {\n\t\"<script>\" // é & b\n}\n");
        let themes = Themes::default();
        let options = Options {
            title: "<a>.rs",
            tab_size: 4,
            line_numbers: true,
            print: false,
        };
        let page = html(
            &registry,
            &rust,
            &text,
            themes.get("Paper", false),
            &options,
        );
        assert!(page.contains("<title>&lt;a&gt;.rs</title>"));
        assert!(!page.contains("<script>"));
        assert!(page.contains("<span class=\"keyword\">fn</span>"), "{page}");
        // Without the tags, the text is what it was.
        let body = page
            .split_once("<pre>")
            .unwrap()
            .1
            .split_once("</pre>")
            .unwrap()
            .0;
        let mut plain = String::new();
        let mut in_tag = false;
        for c in body.replace("<span class=\"l\">", "\n").chars() {
            match c {
                '<' => in_tag = true,
                '>' => in_tag = false,
                c if !in_tag => plain.push(c),
                _ => {}
            }
        }
        let plain = plain
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&amp;", "&");
        assert_eq!(plain[1..], text.to_string());
    }
}
