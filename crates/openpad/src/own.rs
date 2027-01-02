//! The files that people write themselves: settings, themes, languages and
//! snippets. Reads them, says what is wrong with them, and notices when they
//! change, so that it shows at once.

use std::{
    io, mem,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

use gpui::{App, AppContext, BorrowAppContext};
use openpad_core::{
    encoding::Encoding,
    handwritten::{Mistake, did_you_mean},
    line_ending::LineEnding,
    settings::Settings,
    snippets::{self, Snippet},
    storage,
    syntax::Registry,
    theme::Themes,
};

use crate::{
    problems::{self, Problem},
    state::{self, AppState, State},
};

/// A theme, a language, or snippets.
#[derive(Clone, Debug)]
struct OwnFile {
    /// Without the extension.
    name: String,
    path: PathBuf,
    source: String,
    /// What it said when there was no mistake in it. That stays in use until
    /// the mistake is put right.
    good: Option<String>,
}

impl OwnFile {
    fn problem(&self, kind: &str, mistake: Mistake) -> Option<Problem> {
        let about = format!("There is a mistake in your {kind} “{}”.", self.name);
        Problem::of(about, vec![mistake], Some(&self.path))
    }
}

/// When a file was written, and how long it is.
type Stamp = (PathBuf, Option<SystemTime>, u64);

/// What is in the folders for themes, languages and snippets.
#[derive(Clone, Debug, Default)]
pub struct OwnFiles {
    themes: Vec<OwnFile>,
    languages: Vec<OwnFile>,
    snippets: Vec<OwnFile>,
    stamps: Vec<Stamp>,
    /// What is wrong with themes, languages, and snippets.
    problems: [Vec<Problem>; 3],
}

/// The same, and what has changed with it.
pub struct News {
    pub files: OwnFiles,
    pub themes: Option<Themes>,
    pub registry: Option<Registry>,
    pub snippets: Option<Vec<Snippet>>,
}

const FOLDERS: [&str; 3] = ["themes", "languages", "snippets"];

/// Reads all there is in `folder`, or nothing if it is as it was `before`.
pub fn read(folder: &Path, before: &OwnFiles) -> Option<News> {
    let folders = FOLDERS.map(|name| folder.join(name));
    let stamps = folders.iter().flat_map(|folder| list(folder)).map(|path| {
        let data = std::fs::metadata(&path).ok();
        let time = data.as_ref().and_then(|data| data.modified().ok());
        (path, time, data.map_or(0, |data| data.len()))
    });
    let stamps: Vec<Stamp> = stamps.collect();
    if stamps == before.stamps {
        return None;
    }
    let mut problems = [const { Vec::new() }; 3];
    let [in_themes, in_languages, in_snippets] = &mut problems;
    let mut themes = read_folder(&folders[0], &before.themes, in_themes);
    let mut languages = read_folder(&folders[1], &before.languages, in_languages);
    let mut snippets = read_folder(&folders[2], &before.snippets, in_snippets);
    let (all_themes, registry, all_snippets) = (
        make_themes(&mut themes, in_themes),
        make_languages(&mut languages, in_languages),
        make_snippets(&mut snippets, in_snippets),
    );
    Some(News {
        themes: differs(&themes, &before.themes).then_some(all_themes),
        registry: differs(&languages, &before.languages).then_some(registry),
        snippets: differs(&snippets, &before.snippets).then_some(all_snippets),
        files: OwnFiles {
            themes,
            languages,
            snippets,
            stamps,
            problems,
        },
    })
}

fn differs(now: &[OwnFile], before: &[OwnFile]) -> bool {
    let what = |file: &OwnFile| (file.path.clone(), file.source.clone());
    !now.iter().map(what).eq(before.iter().map(what))
}

/// The `.toml` files in a folder, in order.
fn list(folder: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let paths = entries.map(|entry| entry.path()).filter(|path| {
        let name = path.file_name().and_then(|name| name.to_str());
        name.is_some_and(|name| name.ends_with(".toml") && !name.starts_with('.'))
    });
    let mut paths: Vec<PathBuf> = paths.collect();
    paths.sort();
    paths
}

fn read_folder(folder: &Path, before: &[OwnFile], problems: &mut Vec<Problem>) -> Vec<OwnFile> {
    let mut files = Vec::new();
    for path in list(folder) {
        let name = path.file_stem().unwrap_or_default();
        let name = name.to_string_lossy().into_owned();
        let known = before.iter().find(|file| file.path == path);
        match std::fs::read_to_string(&path) {
            Ok(source) => files.push(OwnFile {
                name,
                path,
                source,
                good: known.and_then(|file| file.good.clone()),
            }),
            Err(error) => {
                problems.extend(unreadable(&format!("“{name}.toml”"), &path, &error));
                files.extend(known.cloned());
            }
        }
    }
    files
}

/// Adds the themes that work. They may come in any order, although some are
/// based on others. Returns what is wrong with the rest.
fn add_themes<'a>(
    themes: &mut Themes,
    sources: impl Iterator<Item = (usize, &'a str)>,
) -> Vec<(usize, Mistake)> {
    let mut left: Vec<(usize, &str)> = sources.collect();
    loop {
        let mut mistakes = Vec::new();
        let number = left.len();
        left.retain(|&(index, source)| {
            let mistake = themes.add(source).err();
            mistakes.extend(mistake.clone().map(|mistake| (index, mistake)));
            mistake.is_some()
        });
        if left.len() == number {
            return mistakes;
        }
    }
}

fn make_themes(files: &mut [OwnFile], problems: &mut Vec<Problem>) -> Themes {
    let mut themes = Themes::default();
    let all = files.iter().enumerate();
    let wrong = add_themes(&mut themes, all.map(|(index, own)| (index, &*own.source)));
    // As they were before, and those that are based on them.
    let before = wrong.iter().filter_map(|(index, _)| {
        let good = files[*index].good.as_deref()?;
        Some((*index, good))
    });
    add_themes(&mut themes, before);
    let again = wrong
        .iter()
        .map(|(index, _)| (*index, &*files[*index].source));
    let wrong = add_themes(&mut themes, again);
    for (index, own) in files.iter_mut().enumerate() {
        match wrong.iter().find(|(wrong, _)| *wrong == index) {
            Some((_, mistake)) => problems.extend(own.problem("theme", mistake.clone())),
            None => own.good = Some(own.source.clone()),
        }
    }
    themes
}

fn make_languages(files: &mut [OwnFile], problems: &mut Vec<Problem>) -> Registry {
    let source = |own: &OwnFile| (own.name.clone(), own.source.clone());
    let (registry, errors) = Registry::new(files.iter().map(source));
    let mut has_before = false;
    for own in &mut *files {
        match errors.iter().find(|error| error.language == own.name) {
            Some(error) => {
                problems.extend(own.problem("language", error.mistake.clone()));
                has_before |= own.good.is_some();
            }
            None => own.good = Some(own.source.clone()),
        }
    }
    if !has_before {
        return registry;
    }
    let good = files
        .iter()
        .filter_map(|own| Some((own.name.clone(), own.good.clone()?)));
    Registry::new(good).0
}

fn make_snippets(files: &mut [OwnFile], problems: &mut Vec<Problem>) -> Vec<Snippet> {
    let mut all = snippets::built_in();
    for file in files {
        let own = match snippets::parse(&file.source) {
            Ok(own) => {
                file.good = Some(file.source.clone());
                own
            }
            Err(mistake) => {
                problems.extend(file.problem("file of snippets", mistake));
                let good = file.good.as_deref().map(snippets::parse);
                good.and_then(Result::ok).unwrap_or_default()
            }
        };
        // One's own take the place of those with the same name.
        all.retain(|known| own.iter().all(|own| own.name != known.name));
        all.extend(own);
    }
    all
}

/// What the settings file says. Nothing, if there is none.
pub fn read_settings(path: &Path) -> io::Result<String> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(error),
    }
}

/// The problem that the settings cannot be read.
pub fn unreadable_settings(path: &Path, error: &io::Error) -> Option<Problem> {
    unreadable("your settings", path, error)
}

fn unreadable(what: &str, file: &Path, error: &io::Error) -> Option<Problem> {
    let about = format!("OpenPad++ could not read {what}.");
    let why = storage::explain(error);
    Problem::of(about, vec![why.into()], Some(file))
}

/// Everything that is wrong in these files.
pub fn problems_in(state: &State) -> Vec<Problem> {
    let (settings, mut mistakes) = Settings::parse(&state.settings_source);
    mistakes.extend(state.lost_lines.iter().cloned());
    mistakes.extend(unknown_names(&settings, state));
    // From top to bottom.
    mistakes.sort_by_key(|mistake| mistake.line.unwrap_or(usize::MAX));
    let about = "There is a mistake in your settings.";
    let in_settings = Problem::of(about, mistakes, Some(&state.settings_path));
    let others = state.own.problems.iter().flatten().cloned();
    in_settings.into_iter().chain(others).collect()
}

/// Names in the settings that nothing has: of themes, languages and so on. What
/// reads the file cannot know those.
fn unknown_names(settings: &Settings, state: &State) -> Vec<Mistake> {
    let mut mistakes = Vec::new();
    let mut tell = |path: &[&str], what: String| {
        let line = Settings::line_of(&state.settings_source, path);
        mistakes.push(Mistake { line, what });
    };
    let nothing = |kind: &str, name: &str, guess: String| {
        format!("There is no {kind} called “{name}”{guess}")
    };
    // If there is a mistake in one's own, that is the reason.
    let [in_themes, in_languages, _] = &state.own.problems;
    if in_themes.is_empty() {
        let themes = || state.themes.iter().map(|theme| theme.name.as_str());
        for (setting, name) in [
            ("light-theme", &settings.light_theme),
            ("dark-theme", &settings.dark_theme),
        ] {
            if !themes().any(|known| known.eq_ignore_ascii_case(name)) {
                let guess = did_you_mean(name, themes());
                tell(&[setting], nothing("theme", name, guess));
            }
        }
    }
    if in_languages.is_empty() {
        let registry = &state.registry;
        let ids = || registry.list().map(|(id, _)| id);
        for id in settings.languages.keys() {
            // Here it has to be the id, and not another name.
            let guess = match registry.id_of(id) {
                Some(known) if known == id => continue,
                Some(known) => format!(". Did you mean “{known}”?"),
                None => did_you_mean(id, ids()),
            };
            tell(&["languages", id], nothing("language", id, guess));
        }
        for (pattern, name) in &settings.file_types {
            if registry.id_of(name).is_none() {
                let what = nothing("language", name, did_you_mean(name, ids()));
                tell(&["file-types", pattern], what);
            }
        }
    }
    let encoding = &settings.encoding;
    if encoding.parse::<Encoding>().is_err() {
        let what = nothing("encoding", encoding, String::new());
        tell(&["encoding"], what);
    }
    let endings = [LineEnding::Lf, LineEnding::CrLf, LineEnding::Cr].map(LineEnding::name);
    let chosen = &settings.line_ending;
    if !endings.iter().any(|name| name.eq_ignore_ascii_case(chosen)) {
        let [lf, crlf, cr] = endings;
        let what = format!("“line-ending” can be “{lf}”, “{crlf}” or “{cr}”");
        tell(&["line-ending"], what);
    }
    mistakes
}

/// Tells what is wrong now. What was known before is not told again, as someone
/// may have said that it is fine.
pub fn tell(cx: &mut App) {
    let now = problems_in(cx.state());
    let before = cx
        .update_global(|state: &mut State, _| mem::replace(&mut state.known_problems, now.clone()));
    let is_gone = |problem: &Problem| before.contains(problem) && !now.contains(problem);
    problems::forget(is_gone, cx);
    for problem in &now {
        if !before.contains(problem) {
            problems::report(Some(problem.clone()), cx);
        }
    }
}

/// Notices when any of these files changes.
pub fn watch(cx: &mut App) {
    let path = cx.state().settings_path.clone();
    let time_of = |path: &Path| std::fs::metadata(path).ok()?.modified().ok();
    cx.spawn(async move |cx| {
        let mut seen = time_of(&path);
        loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let time = time_of(&path);
            if time != seen {
                seen = time;
                let source = read_settings(&path);
                cx.update(|cx| state::take_in_settings(source, cx));
            }
            let (folder, known) = cx.update(|cx| {
                let state = cx.state();
                (state.folder.clone(), state.own.clone())
            });
            let looking = cx.background_spawn(async move { read(&folder, &known) });
            if let Some(news) = looking.await {
                cx.update(|cx| take_up(news, cx));
            }
        }
    })
    .detach();
}

/// Uses what people changed, everywhere.
fn take_up(news: News, cx: &mut App) {
    let (new_themes, new_languages) = (news.themes.is_some(), news.registry.is_some());
    cx.update_global(|state: &mut State, _| {
        state.own = Arc::new(news.files);
        if let Some(themes) = news.themes {
            state.themes = themes;
        }
        if let Some(registry) = news.registry {
            state.registry = Arc::new(registry);
        }
        if let Some(snippets) = news.snippets {
            state.snippets = snippets;
        }
    });
    if new_languages {
        state::renew_languages(cx);
    }
    if new_themes {
        state::apply_theme(cx.window_appearance(), cx);
    }
    tell(cx);
    cx.refresh_windows();
}
