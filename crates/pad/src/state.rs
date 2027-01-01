//! What the whole app shares.

use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{App, BorrowAppContext, Global, WeakEntity, WindowAppearance};
use pad_core::{
    session::{Session, Store},
    settings::{Appearance, Settings},
    storage::Versions,
    syntax::Registry,
    theme::Themes,
};

use crate::{buffer::Buffer, skin};

pub struct State {
    pub settings: Arc<Settings>,
    pub settings_path: PathBuf,
    /// What was wrong with the settings file, until someone has seen it.
    pub problems: Vec<String>,
    pub themes: Themes,
    pub registry: Arc<Registry>,
    pub store: Store,
    pub versions: Versions,
    pub session: Session,
    /// Every open document.
    pub buffers: Vec<WeakEntity<Buffer>>,
    /// Makes text larger or smaller everywhere, on top of the font size that is
    /// set.
    pub zoom: f32,
    started: Instant,
    next_id: u64,
}

impl Global for State {}

impl State {
    pub fn new(folder: PathBuf) -> Self {
        let settings_path = folder.join("settings.toml");
        let (settings, mut problems) = Settings::load(&settings_path);
        let mut themes = Themes::default();
        for (name, source) in read_folder(&folder.join("themes")) {
            if let Err(message) = themes.add(&source) {
                problems.push(format!("Theme “{name}”: {message}"));
            }
        }
        let (registry, mistakes) = Registry::new(read_folder(&folder.join("languages")));
        problems.extend(mistakes.iter().map(ToString::to_string));
        let store = Store::new(folder.clone());
        let session = store.load();
        // Names of backups must not repeat, across restarts either.
        let highest = session.documents.iter().map(|document| document.id).max();
        let strays = store.stray_backups(&session).into_iter().max();
        Self {
            settings: Arc::new(settings),
            settings_path,
            problems,
            themes,
            registry: Arc::new(registry),
            versions: Versions::new(folder.join("versions")),
            store,
            session,
            buffers: Vec::new(),
            zoom: 1.0,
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
    let skin = skin::Skin::new(state.themes.get(name, dark));
    skin::set(skin, cx);
    cx.refresh_windows();
}

/// Changes settings and writes them to their file.
pub fn update_settings(cx: &mut App, change: impl FnOnce(&mut Settings)) {
    let mut settings = (*cx.settings()).clone();
    change(&mut settings);
    if settings == *cx.settings() {
        return;
    }
    let settings = Arc::new(settings);
    cx.update_global(|state: &mut State, _| state.settings = settings.clone());
    apply_theme(cx.window_appearance(), cx);
    let path = cx.state().settings_path.clone();
    let source = std::fs::read_to_string(&path).unwrap_or_default();
    let written = settings.write_over(&source);
    if let Err(error) = pad_core::storage::write_atomically(&path, written.as_bytes()) {
        let message = format!(
            "Your settings could not be saved: {}",
            pad_core::storage::explain(&error)
        );
        cx.update_global(|state: &mut State, _| state.problems.push(message));
    }
}
