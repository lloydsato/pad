//! What the whole app shares.

use std::{
    io,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use futures::channel::oneshot;
use gpui::{
    App, AppContext, BorrowAppContext, Bounds, EntityId, Global, Pixels, Task, WeakEntity,
    WindowAppearance,
};
use pad_core::{
    editor::Clip,
    session::{Session, Store},
    settings::{Appearance, Settings},
    snippets::{self, Snippet},
    storage::Versions,
    syntax::Registry,
    theme::Themes,
};

use crate::{
    buffer::Buffer,
    instance::Done,
    problems::{self, Problem},
    skin,
    workspace::Wish,
};

/// What problems are about.
const IN_SETTINGS: &str = "There is a mistake in your settings.";
const IN_SHORTCUTS: &str = "There is a mistake in your shortcuts.";
const NOT_SAVED: &str = "Your settings could not be saved.";

pub struct State {
    /// Where settings and everything else that is kept are.
    pub folder: PathBuf,
    pub settings: Arc<Settings>,
    pub settings_path: PathBuf,
    /// What the settings file said when it was last read or written.
    settings_source: String,
    /// What was wrong with the settings file, until someone has seen it.
    pub problems: Vec<Problem>,
    pub themes: Themes,
    pub registry: Arc<Registry>,
    pub snippets: Vec<Snippet>,
    pub store: Store,
    pub versions: Versions,
    pub session: Session,
    /// How many windows still wait for what was open last time. Until it is
    /// here, nothing may be written over what is known about it.
    pub restoring: usize,
    /// Files to open after that.
    pub wishes: Vec<Wish>,
    /// Every open document.
    pub buffers: Vec<WeakEntity<Buffer>>,
    /// Other programs that wait until a document is closed.
    pub waiting: Vec<(EntityId, Rc<Done>)>,
    /// Makes text larger or smaller everywhere, on top of the font size that is
    /// set.
    pub zoom: f32,
    /// Where the window in front is. Asking the window itself does not work
    /// while it is busy, and a new window is mostly opened from another one.
    pub place: Option<Bounds<Pixels>>,
    /// What was copied lately, newest first. It is nowhere but here, and gone
    /// when the app ends.
    pub clips: Vec<Clip>,
    /// The commands that are switched on in the window in front, for the check
    /// marks in the menus.
    pub switched_on: Vec<&'static str>,
    /// Makes the menu bar anew in a moment.
    pub making_menus: Option<Task<()>>,
    /// Whether what is open is about to be written down.
    pub saves_session: bool,
    /// What is being written in the background.
    unfinished: Vec<oneshot::Receiver<()>>,
    started: Instant,
    next_id: u64,
}

impl Global for State {}

impl State {
    pub fn new(folder: PathBuf) -> Self {
        let settings_path = folder.join("settings.toml");
        let mut problems = Vec::new();
        let settings_source = read_settings(&settings_path).unwrap_or_else(|error| {
            problems.extend(unreadable("your settings", &settings_path, &error));
            String::new()
        });
        let (settings, mistakes) = Settings::parse(&settings_source);
        problems.extend(Problem::of(IN_SETTINGS, mistakes, Some(&settings_path)));
        let mut read_all = |name: &str| read_folder(&folder.join(name), &mut problems);
        let (own_themes, own_languages, own_snippets) = (
            read_all("themes"),
            read_all("languages"),
            read_all("snippets"),
        );

        let mut themes = Themes::default();
        // Some are based on others, in any order.
        let mut left: Vec<(OwnFile, String)> = Vec::new();
        left.extend(own_themes.into_iter().map(|own| (own, String::new())));
        loop {
            let number = left.len();
            left.retain_mut(|(own, message)| match themes.add(&own.source) {
                Ok(()) => false,
                Err(problem) => {
                    *message = problem;
                    true
                }
            });
            if left.len() == number {
                break;
            }
        }
        problems.extend(
            left.iter()
                .filter_map(|(own, message)| own.problem("theme", message)),
        );
        let sources = own_languages.iter();
        let sources = sources.map(|own| (own.name.clone(), own.source.clone()));
        let (registry, mistakes) = Registry::new(sources);
        problems.extend(mistakes.iter().filter_map(|mistake| {
            let mut all = own_languages.iter();
            let own = all.find(|own| own.name == mistake.language)?;
            own.problem("language", &mistake.message)
        }));
        let mut snippets = snippets::built_in();
        for file in own_snippets {
            match snippets::parse(&file.source) {
                Ok(own) => {
                    // One's own take the place of those with the same name.
                    snippets.retain(|known| own.iter().all(|own| own.name != known.name));
                    snippets.extend(own);
                }
                Err(message) => problems.extend(file.problem("file of snippets", &message)),
            }
        }
        let store = Store::new(folder.clone());
        let session = store.load();
        // Names of backups must not repeat, across restarts either.
        let highest = session.documents.iter().map(|document| document.id).max();
        let strays = store.stray_backups(&session).into_iter().max();
        Self {
            settings: Arc::new(settings),
            settings_path,
            settings_source,
            problems,
            themes,
            registry: Arc::new(registry),
            snippets,
            versions: Versions::new(folder.join("versions")),
            store,
            session,
            restoring: 0,
            wishes: Vec::new(),
            folder,
            buffers: Vec::new(),
            waiting: Vec::new(),
            clips: Vec::new(),
            switched_on: Vec::new(),
            making_menus: None,
            saves_session: false,
            unfinished: Vec::new(),
            zoom: 1.0,
            place: None,
            started: Instant::now(),
            next_id: highest.max(strays).unwrap_or(0) + 1,
        }
    }

    pub fn now(&self) -> Duration {
        self.started.elapsed()
    }

    pub fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id - 1
    }
}

/// A file someone wrote for Pad, such as a theme.
struct OwnFile {
    /// Without the extension.
    name: String,
    path: PathBuf,
    source: String,
}

impl OwnFile {
    fn problem(&self, kind: &str, message: &str) -> Option<Problem> {
        let about = format!("There is a mistake in your {kind} “{}”.", self.name);
        Problem::of(about, vec![message.to_owned()], Some(&self.path))
    }
}

/// The `.toml` files in a folder, by name.
fn read_folder(folder: &Path, problems: &mut Vec<Problem>) -> Vec<OwnFile> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut files = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let name = path.file_stem().and_then(|name| name.to_str());
        let Some(name) = name.map(str::to_owned) else {
            continue;
        };
        if name.starts_with('.') || path.extension().is_none_or(|it| it != "toml") {
            continue;
        }
        match std::fs::read_to_string(&path) {
            Ok(source) => files.push(OwnFile { name, path, source }),
            Err(error) => problems.extend(unreadable(&format!("“{name}.toml”"), &path, &error)),
        }
    }
    files.sort_by(|a, b| a.name.cmp(&b.name));
    files
}

pub trait AppState {
    fn state(&self) -> &State;
    fn settings(&self) -> Arc<Settings>;
}

impl AppState for App {
    fn state(&self) -> &State {
        self.global::<State>()
    }

    fn settings(&self) -> Arc<Settings> {
        self.state().settings.clone()
    }
}

/// Puts the right theme on for the settings and the time of day.
pub fn apply_theme(system: WindowAppearance, cx: &mut App) {
    let state = cx.state();
    let dark = match state.settings.appearance {
        Appearance::System => matches!(
            system,
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        ),
        Appearance::Light => false,
        Appearance::Dark => true,
    };
    let name = if dark {
        &state.settings.dark_theme
    } else {
        &state.settings.light_theme
    };
    let skin = skin::Skin::new(state.themes.get(name, dark), state.settings.ruled_paper);
    skin::set(skin, cx);
    cx.refresh_windows();
}

/// Uses other settings everywhere.
fn use_settings(settings: Settings, cx: &mut App) {
    let keys_changed = settings.shortcuts != cx.settings().shortcuts;
    cx.update_global(|state: &mut State, _| state.settings = Arc::new(settings));
    apply_theme(cx.window_appearance(), cx);
    if keys_changed {
        bind_keys(cx);
    }
}

/// Makes the shortcuts those of the settings, in the menus too.
pub fn bind_keys(cx: &mut App) {
    let mistakes = crate::commands::bind_keys(cx);
    let file = cx.state().settings_path.clone();
    problems::forget(|problem| problem.about == IN_SHORTCUTS, cx);
    problems::report(Problem::of(IN_SHORTCUTS, mistakes, Some(&file)), cx);
    crate::commands::set_menus(cx);
}

/// Keeps what was copied, for pasting it again when something else has been
/// copied since.
pub fn remember_clip(clip: Clip, cx: &mut App) {
    /// More than that is hard to choose from, and too much to hold on to.
    const MOST: usize = 30;
    const MOST_BYTES: usize = 16 << 20;
    if clip.text.is_empty() {
        return;
    }
    cx.update_global(|state: &mut State, _| {
        let clips = &mut state.clips;
        clips.retain(|known| known.text != clip.text);
        // What was added to takes the place of what it was added to.
        if let Some(last) = clips.first()
            && clip.text.len() > last.text.len()
            && clip.text.starts_with(&last.text)
            && clip.text[last.text.len()..].starts_with(['\n', '\r'])
        {
            clips.remove(0);
        }
        clips.insert(0, clip);
        let mut bytes = 0;
        let fitting = clips.iter().take(MOST).take_while(|clip| {
            bytes += clip.text.len();
            bytes <= MOST_BYTES
        });
        // The last one stays, however large it is.
        let kept = fitting.count().max(1);
        clips.truncate(kept);
    });
}

/// Does something in the background that the app waits for before it ends, such
/// as writing a file.
pub fn see_through<T: Send + 'static>(
    work: impl Future<Output = T> + Send + 'static,
    cx: &mut App,
) -> Task<T> {
    let (done, ended) = oneshot::channel::<()>();
    cx.update_global(|state: &mut State, _| {
        state
            .unfinished
            .retain_mut(|ended| ended.try_recv() == Ok(None));
        state.unfinished.push(ended);
    });
    cx.background_spawn(async move {
        let result = work.await;
        drop(done);
        result
    })
}

/// Waits for all of that. Not for ever, because disks can go away.
pub fn wait_for_writing(cx: &mut App) {
    let unfinished = cx.update_global(|state: &mut State, _| std::mem::take(&mut state.unfinished));
    let all = futures::future::join_all(unfinished);
    let patience = Duration::from_secs(10);
    let _ = cx.foreground_executor().block_with_timeout(patience, all);
}

/// What is in the settings file. Nothing, if there is none.
fn read_settings(path: &Path) -> io::Result<String> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(error),
    }
}

fn unreadable(what: &str, file: &Path, error: &io::Error) -> Option<Problem> {
    let about = format!("Pad could not read {what}.");
    let why = pad_core::storage::explain(error);
    Problem::of(about, vec![why], Some(file))
}

/// Changes settings and writes them to their file.
pub fn update_settings(cx: &mut App, change: impl FnOnce(&mut Settings)) {
    let path = cx.state().settings_path.clone();
    let source = read_settings(&path);
    if let Ok(source) = &source {
        // Changed by hand a moment ago.
        take_in(source, cx);
    }
    let mut settings = (*cx.settings()).clone();
    change(&mut settings);
    if settings == *cx.settings() {
        return;
    }
    // What someone wrote there by hand stays as it is, comments included.
    let written = source.and_then(|source| {
        let written = settings.write_over(&source);
        pad_core::storage::write_atomically(&path, written.as_bytes())?;
        Ok(written)
    });
    use_settings(settings, cx);
    problems::forget(|problem| problem.about == NOT_SAVED, cx);
    match written {
        Ok(written) => {
            cx.update_global(|state: &mut State, _| state.settings_source = written);
        }
        Err(error) => {
            let why = pad_core::storage::explain(&error);
            problems::report(Problem::of(NOT_SAVED, vec![why], None), cx);
        }
    }
}

/// Uses what is in the settings file, unless it is known already.
fn take_in(source: &str, cx: &mut App) {
    // Written by Pad itself, most likely.
    if source == cx.state().settings_source {
        return;
    }
    let (settings, mistakes) = Settings::parse(source);
    // Half a file is no reason to lose every setting.
    let is_broken = !mistakes.is_empty() && settings == Settings::default();
    let file = cx.state().settings_path.clone();
    cx.update_global(|state: &mut State, _| state.settings_source = source.to_owned());
    problems::forget(|problem| problem.file.as_ref() == Some(&file), cx);
    problems::report(Problem::of(IN_SETTINGS, mistakes, Some(&file)), cx);
    if !is_broken {
        use_settings(settings, cx);
    }
    cx.refresh_windows();
}

/// Notices when the settings file is changed by hand.
pub fn watch_settings(cx: &mut App) {
    let path = cx.state().settings_path.clone();
    let time_of = move |path: &Path| std::fs::metadata(path).ok()?.modified().ok();
    cx.spawn(async move |cx| {
        let mut seen = time_of(&path);
        loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let time = time_of(&path);
            if time == seen {
                continue;
            }
            seen = time;
            let source = read_settings(&path);
            cx.update(|cx| match source {
                Ok(source) => take_in(&source, cx),
                Err(error) => {
                    problems::report(unreadable("your settings", &path, &error), cx);
                }
            });
        }
    })
    .detach();
}
