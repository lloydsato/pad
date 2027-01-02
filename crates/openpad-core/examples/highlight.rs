//! Prints a file with its highlighting, to check a language definition by eye:
//!
//! ```sh
//! cargo run -p openpad-core --example highlight -- src/main.rs
//! cargo run -p openpad-core --example highlight -- --plain --as rust - < snippet
//! ```

use std::{io::Read, path::Path, time::Instant};

use openpad_core::{
    Text,
    syntax::{Highlighter, Registry, Style, symbols},
};

fn main() {
    let mut plain = false;
    let mut language = None;
    let mut path = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--plain" => plain = true,
            "--as" => language = args.next(),
            _ => path = Some(arg),
        }
    }
    let path = path.expect("usage: highlight [--plain] [--as LANGUAGE] FILE");
    let source = if path == "-" {
        let mut source = String::new();
        std::io::stdin().read_to_string(&mut source).unwrap();
        source
    } else {
        String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned()
    };
    let text = Text::from(source);

    let started = Instant::now();
    let registry = Registry::builtin();
    let loaded = started.elapsed();
    let language = match language {
        Some(name) => registry.by_name(&name).expect("no such language"),
        None => registry.detect(Some(Path::new(&path)), &text.line(0)),
    };
    let compiled = started.elapsed() - loaded;
    let mut highlighter = Highlighter::new(registry.clone(), language.clone(), &text);
    highlighter.advance(&text, usize::MAX, usize::MAX);
    let lexed = started.elapsed() - loaded - compiled;

    for line in 0..text.line_count() {
        let content = text.line(line);
        let mut position = 0;
        let mut out = String::new();
        for token in highlighter.tokens(&text, line).iter() {
            let (start, end) = (token.start as usize, token.end as usize);
            out.push_str(&content[position..start]);
            let piece = &content[start..end];
            if plain {
                out.push_str(&format!("‹{}:{piece}›", token.style.name()));
            } else {
                out.push_str(&format!("\x1b[{}m{piece}\x1b[0m", colour(token.style)));
            }
            position = end;
        }
        out.push_str(&content[position..]);
        println!("{out}");
    }
    eprintln!(
        "{}: {} lines, {} bytes; registry {loaded:?}, grammar {compiled:?}, lexing {lexed:?}",
        language.name,
        text.line_count(),
        text.len(),
    );
    for symbol in symbols(&registry, &language, &text, || false) {
        eprintln!(
            "{:>6}  {}{} {}",
            symbol.line + 1,
            "  ".repeat(symbol.depth),
            symbol.kind.label(),
            symbol.name
        );
    }
}

fn colour(style: Style) -> &'static str {
    match style {
        Style::Comment | Style::Doc | Style::Quote => "90",
        Style::Keyword | Style::Preprocessor | Style::Tag | Style::Marker => "94",
        Style::Type => "95",
        Style::Function | Style::Macro => "36",
        Style::String | Style::Code | Style::Link | Style::Regex => "31",
        Style::Number | Style::Constant | Style::Escape | Style::Label => "33",
        Style::Attribute | Style::Property | Style::Variable => "32",
        Style::Heading | Style::Strong => "1;94",
        Style::Inserted => "42;30",
        Style::Deleted | Style::Error => "41;97",
        _ => "0",
    }
}
