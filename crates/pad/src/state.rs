//! What the whole app shares.

use std::{
    path::PathBuf,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{App, BorrowAppContext, Bounds, EntityId, Global, Pixels, WeakEntity, WindowAppearance};
use pad_core::{
    session::{Session, Store},
    settings::{Appearance, Settings},
    snippets::{self, Snippet},
    storage::Versions,
    syntax::Registry,
    theme::Themes,
};

use crate::{buffer::Buffer, instance::Done, skin, workspace::Wish};

pub struct State {
    /// Where settings and everything else that is kept are.
    pub folder: PathBuf,
    pub settings: Arc<Settings>,
    pub settings_path: PathBuf,
    /// What the settings file said when it was last read or written.
    settings_source: String,
    /// What was wrong with the settings file, until someone has seen it.
    pub problems: Vec<String>,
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
    started: Instant,
    next_id: u64,
}

impl Global for State {}

impl State {
    pub fn new(folder: PathBuf) -> Self {
        let settings_path = folder.join("settings.toml");
        let settings_source = std::fs::read_to_string(&settings_path).unwrap_or_default();
        let (settings, mut problems) = Settings::load(&settings_path);
        let mut themes = Themes::default();
        for (name, source) in read_folder(&folder.join("themes")) {
            if let Err(message) = themes.add(&source) {
                problems.push(format!("Theme “{name}”: {message}"));
            }
        }
        let (registry, mistakes) = Registry::new(read_folder(&folder.join("languages")));
        problems.extend(mistakes.iter().map(ToString::to_string));
        let mut snippets = snippets::built_in();
        for (name, source) in read_folder(&folder.join("snippets")) {
            match snippets::parse(&source) {
                Ok(own) => {
                    // One's own take the place of those with the same name.
                    snippets.retain(|known| own.iter().all(|own| own.name != known.name));
                    snippets.extend(own);
                }
                Err(message) => problems.push(format!("Snippets “{name}”: {message}")),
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

/// The `.toml` files in a folder, by name without the extension.
fn read_folder(folder: &std::path::Path) -> Vec<(String, String)> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut files: Vec<(String, String)> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let name = path.file_stem()?.to_str()?.to_owned();
            if path.extension()? != "toml" {
                return None;
            }
            Some((name, std::fs::read_to_string(&path).ok()?))
        })
        .collect();
    files.sort();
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
        let problems = crate::commands::bind_keys(cx);
        cx.update_global(|state: &mut State, _| state.problems.extend(problems));
        crate::commands::set_menus(cx);
    }
}

/// Changes settings and writes them to their file.
pub fn update_settings(cx: &mut App, change: impl FnOnce(&mut Settings)) {
    let mut settings = (*cx.settings()).clone();
    change(&mut settings);
    if settings == *cx.settings() {
        return;
    }
    let path = cx.state().settings_path.clone();
    // What someone wrote there by hand stays as it is, comments included.
    let source = std::fs::read_to_string(&path).unwrap_or_default();
    let written = settings.write_over(&source);
    use_settings(settings, cx);
    let result = pad_core::storage::write_atomically(&path, written.as_bytes());
    cx.update_global(|state: &mut State, _| match result {
        Ok(()) => state.settings_source = written,
        Err(error) => state.problems.push(format!(
            "Your settings could not be saved: {}",
            pad_core::storage::explain(&error)
        )),
    });
}

/// Notices when the settings file is changed by hand.
pub fn watch_settings(cx: &mut App) {
    let path = cx.state().settings_path.clone();
    let time_of = move |path: &std::path::Path| std::fs::metadata(path).ok()?.modified().ok();
    cx.spawn(async move |cx| {
        let mut seen = time_of(&path);
        loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let time = time_of(&path);
            if time == seen {
                continue;
            }
            seen = time;
            let source = std::fs::read_to_string(&path).unwrap_or_default();
            cx.update(|cx| {
                // Written by Pad itself.
                if source == cx.state().settings_source {
                    return;
                }
                let (settings, problems) = Settings::parse(&source);
                // Half a file, or one with a mistake in it, is no reason to
                // lose every setting.
                let is_broken = !problems.is_empty() && settings == Settings::default();
                cx.update_global(|state: &mut State, _| {
                    state.settings_source = source;
                    state.problems.extend(problems);
                });
                if !is_broken {
                    use_settings(settings, cx);
                }
                cx.refresh_windows();
            });
        }
    })
    .detach();
}
