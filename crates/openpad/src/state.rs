//! What the whole app shares.

use std::{
    io,
    path::PathBuf,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use futures::channel::oneshot;
use gpui::{
    App, AppContext, BorrowAppContext, Bounds, EntityId, Global, Pixels, Task, WeakEntity,
    WindowAppearance,
};
use openpad_core::{
    editor::Clip,
    handwritten::Mistake,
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
    own::{self, OwnFiles},
    problems::{self, Problem},
    skin,
    workspace::Wish,
};

/// What problems are about.
const IN_SHORTCUTS: &str = "There is a mistake in your shortcuts.";
const NOT_SAVED: &str = "Your settings could not be saved.";

pub struct State {
    /// Where settings and everything else that is kept are.
    pub folder: PathBuf,
    pub settings: Arc<Settings>,
    pub settings_path: PathBuf,
    /// What the settings file said when it was last read or written.
    pub settings_source: String,
    /// What is wrong with the settings and other files, until someone has seen
    /// it.
    pub problems: Vec<Problem>,
    /// The same, seen or not.
    pub known_problems: Vec<Problem>,
    /// What was wrong with lines of the settings that OpenPad++ made comments of.
    pub lost_lines: Vec<Mistake>,
    /// Themes, languages and snippets that people wrote.
    pub own: Arc<OwnFiles>,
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
        let mut unreadable = None;
        let settings_source = own::read_settings(&settings_path).unwrap_or_else(|error| {
            unreadable = own::unreadable_settings(&settings_path, &error);
            String::new()
        });
        let (settings, _) = Settings::parse(&settings_source);
        let news = own::read(&folder, &OwnFiles::default());
        let (own, themes, registry, snippets) = match news {
            Some(news) => (news.files, news.themes, news.registry, news.snippets),
            None => Default::default(),
        };
        let store = Store::new(folder.clone());
        let session = store.load();
        // Names of backups must not repeat, across restarts either.
        let highest = session.documents.iter().map(|document| document.id).max();
        let strays = store.stray_backups(&session).into_iter().max();
        let mut state = Self {
            settings: Arc::new(settings),
            settings_path,
            settings_source,
            problems: unreadable.into_iter().collect(),
            known_problems: Vec::new(),
            lost_lines: Vec::new(),
            themes: themes.unwrap_or_default(),
            registry: registry.map_or_else(Registry::builtin, Arc::new),
            snippets: snippets.unwrap_or_else(snippets::built_in),
            own: Arc::new(own),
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
        };
        state.known_problems = own::problems_in(&state);
        state.problems.extend(state.known_problems.iter().cloned());
        state
    }

    pub fn now(&self) -> Duration {
        self.started.elapsed()
    }

    pub fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id - 1
    }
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
    let before = cx.settings();
    let new_keys = settings.shortcuts != before.shortcuts;
    let new_types = settings.file_types != before.file_types;
    cx.update_global(|state: &mut State, _| state.settings = Arc::new(settings));
    apply_theme(cx.window_appearance(), cx);
    if new_keys {
        bind_keys(cx);
    }
    if new_types {
        renew_languages(cx);
    }
}

/// Finds out anew which language each open document is in, as languages are not
/// what they were.
pub fn renew_languages(cx: &mut App) {
    let open = cx.state().buffers.iter().filter_map(|it| it.upgrade());
    for buffer in open.collect::<Vec<_>>() {
        buffer.update(cx, |buffer, cx| buffer.renew_language(cx));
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

/// Changes settings and writes them to their file.
pub fn update_settings(cx: &mut App, change: impl FnOnce(&mut Settings)) {
    let path = cx.state().settings_path.clone();
    let source = own::read_settings(&path);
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
        openpad_core::storage::write_atomically(&path, written.as_bytes())?;
        Ok((written, Settings::lost_lines(&source)))
    });
    problems::forget(|problem| problem.about == NOT_SAVED, cx);
    match written {
        Ok((written, lost)) => cx.update_global(|state: &mut State, _| {
            state.settings_source = written;
            state.lost_lines.extend(lost);
        }),
        Err(error) => {
            let why = openpad_core::storage::explain(&error);
            problems::report(Problem::of(NOT_SAVED, vec![why.into()], None), cx);
        }
    }
    use_settings(settings, cx);
    // That may have put something right.
    own::tell(cx);
}

/// Uses what the settings file says, if it can be read.
pub fn take_in_settings(source: io::Result<String>, cx: &mut App) {
    let file = cx.state().settings_path.clone();
    match source {
        Ok(source) => {
            let was_unreadable = own::unreadable_settings(&file, &io::Error::other(""));
            let about = was_unreadable.map(|problem| problem.about);
            problems::forget(|problem| Some(&problem.about) == about.as_ref(), cx);
            take_in(&source, cx);
        }
        Err(error) => problems::report(own::unreadable_settings(&file, &error), cx),
    }
}

/// The same for what is known to be in it, unless it was known before.
fn take_in(source: &str, cx: &mut App) {
    // Written by OpenPad++ itself, most likely.
    if source == cx.state().settings_source {
        return;
    }
    let (settings, mistakes) = Settings::parse(source);
    // Half a file is no reason to lose every setting.
    let is_broken = !mistakes.is_empty() && settings == Settings::default();
    cx.update_global(|state: &mut State, _| {
        state.settings_source = source.to_owned();
        state.lost_lines.clear();
    });
    if !is_broken {
        use_settings(settings, cx);
    }
    own::tell(cx);
    cx.refresh_windows();
}
