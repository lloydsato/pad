//! What the documentation shows has to work.

use pad_core::{
    settings::Settings,
    snippets,
    syntax::{Registry, SymbolKind},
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
    assert_eq!(problems, [""; 0]);
    assert_eq!(settings.rulers, [80, 100]);
    assert_eq!(settings.shortcuts.len(), 5);
    // Whatever can be set is in the example.
    let known = toml::to_string(&Settings::default()).unwrap();
    let keys = known.lines().filter_map(|line| line.split_once(" = "));
    for (key, _) in keys {
        assert!(all.contains(&format!("\n{key} = ")), "{key} is missing");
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
    let names: Vec<&str> = list.split('`').skip(1).step_by(2).collect();
    assert_eq!(names.len(), 15);
    for name in names {
        assert!(SymbolKind::parse(name).is_some(), "{name}");
    }
}
