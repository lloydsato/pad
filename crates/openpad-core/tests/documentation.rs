//! What the documentation shows has to work.

use openpad_core::{
    settings::Settings,
    snippets,
    syntax::{LanguageFile, Registry, Style, SymbolKind},
    theme::Themes,
};

fn page(name: &str) -> String {
    let path = format!("{}/../../docs/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(path).unwrap().replace("\r\n", "\n")
}

/// The examples in a page, in one language.
fn examples(name: &str, language: &str) -> Vec<String> {
    let text = page(name);
    let start = format!("```{language}\n");
    let blocks = text.split(&start).skip(1);
    let blocks = blocks.map(|rest| rest.split("\n```").next().unwrap().to_owned());
    blocks.collect()
}

#[test]
fn every_setting_is_explained() {
    let [all] = &examples("settings.md", "toml")[..] else {
        panic!("there should be one example with everything in it");
    };
    let (settings, problems) = Settings::parse(all);
    assert_eq!(problems, []);
    assert_eq!(settings.rulers, [80, 100]);
    assert_eq!(settings.shortcuts.len(), 5);
    // It shows what is usual, except for what nobody has without asking.
    let usual = Settings {
        rulers: settings.rulers.clone(),
        line_ending: "LF".to_owned(),
        file_types: settings.file_types.clone(),
        languages: settings.languages.clone(),
        shortcuts: settings.shortcuts.clone(),
        ..Settings::default()
    };
    assert_eq!(settings, usual);
    // Whatever can be set is in the example.
    let known = toml::to_string(&Settings::default()).unwrap();
    let keys = known.lines().filter_map(|line| line.split_once(" = "));
    for (key, _) in keys {
        assert!(all.contains(&format!("\n{key} = ")), "{key} is missing");
    }
    // So is everything that something can be set to.
    for line in all.lines() {
        let Some((key, rest)) = line.split_once(" = \"") else {
            continue;
        };
        let Some((value, more)) = rest.split_once("# or ") else {
            continue;
        };
        let words = more.split('"').skip(1).step_by(2);
        let mut words: Vec<&str> = words.chain(value.split('"').next()).collect();
        for word in &words {
            let problems = Settings::parse(&format!("{key} = \"{word}\"")).1;
            assert_eq!(problems, [], "{key}");
        }
        let problem = &Settings::parse(&format!("{key} = \"x\"")).1;
        // Only what is one of a few says which there are.
        let Some(problem) = problem.first() else {
            continue;
        };
        let known = problem.what.split(['“', '”']).skip(3).step_by(2);
        let mut known: Vec<&str> = known.collect();
        known.sort_unstable();
        words.sort_unstable();
        assert_eq!(words, known, "{key}");
    }
}

#[test]
fn themes_can_be_made_like_that() {
    let mut themes = Themes::default();
    for example in examples("themes.md", "toml") {
        themes.add(&example).unwrap();
    }
    let theme = themes.get("Evening", true);
    assert!(theme.name == "Evening" && theme.is_dark && theme.is_ruled);
}

/// What is in backticks.
fn names(text: &str) -> Vec<&str> {
    text.split('`').skip(1).step_by(2).collect()
}

#[test]
fn everything_in_a_theme_is_explained() {
    let text = page("themes.md");
    let part = |heading: &str| {
        let rest = text.split(heading).nth(1).expect(heading);
        rest.split("\n## ").next().unwrap()
    };
    // With all colors from the table, no other theme is needed.
    let table = part("## Colors\n").trim().split("\n\n").next().unwrap();
    let keys = names(table).into_iter().map(|key| match key {
        "pens" => "pens = ['#111', '#222', '#333', '#444', '#555']".to_owned(),
        key => format!("{key} = '#123456'"),
    });
    let keys: Vec<String> = keys.collect();
    let source = format!("name = 'All'\n[colors]\n{}", keys.join("\n"));
    Themes::default().add(&source).unwrap();
    for margin in ["single", "double", "none"] {
        assert!(part("## Colors\n").contains(&format!("`\"{margin}\"`")));
        let source = format!("name = 'All'\nbased-on = 'Ink'\nmargin = '{margin}'");
        Themes::default().add(&source).unwrap();
    }

    let mut paragraphs = part("## Kinds of text\n").trim().split("\n\n");
    let mut kinds = names(paragraphs.next().unwrap());
    let mut known: Vec<&str> = Style::ALL.iter().map(|style| style.name()).collect();
    known.retain(|name| *name != "text");
    kinds.sort_unstable();
    known.sort_unstable();
    assert_eq!(kinds, known);
    let about = names(paragraphs.next().unwrap());
    let [color, bold, italic, underline, rest @ ..] = &about[..] else {
        panic!("{about:?}");
    };
    let look =
        format!("{{ {color} = '#123', {bold} = true, {italic} = true, {underline} = true }}");
    let source = format!("name = 'All'\nbased-on = 'Ink'\n[syntax]\nlink = {look}");
    Themes::default().add(&source).unwrap();
    for pair in rest.chunks(2) {
        let [kind, general] = pair else {
            panic!("{rest:?}");
        };
        let kind = Style::parse(kind).unwrap();
        assert_eq!(kind.fallback().name(), *general, "{kind:?}");
    }
}

#[test]
fn languages_can_be_made_like_that() {
    let examples = examples("languages.md", "toml");
    let [recipe, python, rules] = &examples[..] else {
        panic!("there are {} examples", examples.len());
    };
    let named = |id: &str, source: &String| (id.to_owned(), source.clone());
    let (registry, errors) = Registry::new([
        named("recipe", recipe),
        named("my-python", python),
        named("rules", rules),
    ]);
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(registry.check("recipe").unwrap().name, "Recipe");
    for id in ["my-python", "rules"] {
        registry.check(id).unwrap();
    }
}

/// What can be in a part of a language file, from what is said about something
/// that cannot.
fn known_in(source: &str) -> Vec<String> {
    let error = toml::from_str::<LanguageFile>(source).unwrap_err();
    let (_, known) = error.message().split_once("expected one of ").unwrap();
    let mut known: Vec<String> = names(known).into_iter().map(str::to_owned).collect();
    known.sort_unstable();
    known
}

#[test]
fn every_key_of_a_language_is_explained() {
    let text = page("languages.md");
    // What is in the first column of a table.
    let keys = |heading: &str| {
        let table = text.split(heading).nth(1).expect(heading);
        let rows = table.trim_start().lines();
        let rows = rows.take_while(|row| row.starts_with('|'));
        let cells = rows.filter_map(|row| row.split('|').nth(1));
        let mut keys: Vec<String> = cells.flat_map(names).map(str::to_owned).collect();
        keys.sort_unstable();
        keys
    };
    assert_eq!(keys("## All keys\n"), known_in("nothing = 1"));
    let in_rule = keys(
        "| In a rule               | What it does                                                         |\n",
    );
    assert_eq!(in_rule, known_in("rules = [{ nothing = 1 }]"));
    let in_state = keys(
        "| In a state                | What it does                                                       |\n",
    );
    assert_eq!(in_state, known_in("states.a.nothing = 1"));
    for key in known_in("symbols = [{ nothing = 1 }]") {
        assert!(text.contains(&format!("`{key}`")), "{key}");
    }
}

#[test]
fn snippets_can_be_made_like_that() {
    let example = &examples("automation.md", "toml")[0];
    let snippets = snippets::parse(example).unwrap();
    assert_eq!(snippets.len(), 2);
    assert!(snippets.iter().any(|snippet| snippet.fits("text")));
}

#[test]
fn the_kinds_of_symbols_are_all_there() {
    let text = page("languages.md");
    let list = text.split("kinds of symbols are").nth(1).unwrap();
    let list = list.split(".\n").next().unwrap();
    let names = names(list);
    assert_eq!(names.len(), 15);
    for name in names {
        assert!(SymbolKind::parse(name).is_some(), "{name}");
    }
}
