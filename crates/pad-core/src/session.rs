//! What is open, kept so that everything is back after a restart, a crash or a
//! power cut, unsaved text included.

use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
};

use serde::{Deserialize, Serialize};

use crate::{
    display::Fold,
    marks::Mark,
    selection::{Selection, Selections},
    storage::{Stamp, write_atomically},
    text::Text,
};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub documents: Vec<DocumentState>,
    pub windows: Vec<WindowState>,
    /// Newest first.
    pub recent_files: Vec<PathBuf>,
    pub recent_folders: Vec<PathBuf>,
    pub searches: Vec<String>,
    pub replacements: Vec<String>,
    /// Commands used from the palette, newest first.
    pub recent_commands: Vec<String>,
    /// The number for the next untitled note.
    pub next_note: usize,
}

/// A document, whichever windows it is shown in.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DocumentState {
    pub id: u64,
    pub path: Option<PathBuf>,
    /// The name of a note that has no file.
    pub title: Option<String>,
    /// Its text differs from the file, or it has no file: the text is in the
    /// backup named after `id`.
    pub has_backup: bool,
    /// What the file looked like when the backup was made.
    pub stamp: Option<SavedStamp>,
    pub language: Option<String>,
    pub encoding: Option<String>,
    pub line_ending: Option<String>,
    pub indent: Option<(usize, bool)>,
    pub bookmarks: Vec<usize>,
    pub marks: Vec<Mark>,
    pub is_read_only: bool,
}

/// The time a file was changed, and its length, in a form that can be written
/// down.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedStamp(pub u128, pub u64);

impl From<Stamp> for SavedStamp {
    fn from(stamp: Stamp) -> Self {
        Self(stamp.nanoseconds(), stamp.length())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowState {
    /// Left, top, width, height.
    pub bounds: Option<[f32; 4]>,
    /// The display it was on.
    pub display: Option<String>,
    pub is_maximized: bool,
    pub is_fullscreen: bool,
    pub folders: Vec<PathBuf>,
    pub expanded: Vec<PathBuf>,
    /// From left to right.
    pub tabs: Vec<TabState>,
    /// One, or two in a split window.
    pub panes: Vec<PaneState>,
    pub active_pane: usize,
    pub is_split_down: bool,
    /// How much of the window the first pane gets.
    pub split: Option<f32>,
    /// Which part of the sidebar is open, if it is.
    pub sidebar: Option<String>,
    pub sidebar_width: Option<f32>,
    pub results_height: Option<f32>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TabState {
    pub document: u64,
    pub is_pinned: bool,
    pub follows: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaneState {
    /// The document it shows.
    pub document: Option<u64>,
    /// Where it is in this and in others it has shown.
    pub views: Vec<ViewState>,
}

/// Where someone was in a document.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ViewState {
    pub document: u64,
    /// Anchor and head of each selection.
    pub selections: Vec<(usize, usize)>,
    pub primary: usize,
    /// The line at the top, and how far it is scrolled past, in rows.
    pub scroll: (usize, f32),
    /// First and last line of each fold.
    pub folds: Vec<(usize, usize)>,
    pub wrap: Option<crate::settings::Wrap>,
}

impl ViewState {
    pub fn keep_selections(&mut self, selections: &Selections) {
        // Nobody misses the rest of thousands of carets.
        self.selections = selections
            .iter()
            .take(1000)
            .map(|selection| (selection.anchor, selection.head))
            .collect();
        self.primary = selections.primary_index().min(self.selections.len() - 1);
    }

    pub fn restored_selections(&self, text: &Text) -> Selections {
        if self.selections.is_empty() {
            return Selections::single(Selection::caret(0));
        }
        let list = self
            .selections
            .iter()
            .map(|&(anchor, head)| Selection::new(anchor, head));
        Selections::new(list, self.primary).clipped(text)
    }

    /// The folds that still make sense in a text.
    pub fn restored_folds(&self, text: &Text) -> Vec<Fold> {
        self.folds
            .iter()
            .map(|&(first, last)| Fold { first, last })
            .filter(|fold| fold.first < fold.last && fold.last < text.line_count())
            .collect()
    }
}

/// Remembers something as the most recent.
pub fn remember<T: PartialEq>(list: &mut Vec<T>, item: T, limit: usize) {
    list.retain(|other| *other != item);
    list.insert(0, item);
    list.truncate(limit);
}

/// Where the session and the backups of unsaved text are.
///
/// Writing happens on background threads, where a later write can overtake an
/// earlier one. Everything written therefore comes with a number, taken when it
/// was decided on, and whatever is older than what is already there is left
/// out.
#[derive(Clone, Debug)]
pub struct Store {
    folder: PathBuf,
    /// The number of the last write of each backup, and of the session at
    /// [`SESSION`].
    written: Arc<Mutex<HashMap<u64, u64>>>,
    /// One count for everything: a document that is closed and opened again
    /// must not start over.
    numbers: Arc<AtomicU64>,
}

/// Stands for the session among the backups. No document has this id.
const SESSION: u64 = u64::MAX;

impl Store {
    pub fn new(folder: PathBuf) -> Self {
        Self {
            folder,
            written: Arc::default(),
            numbers: Arc::default(),
        }
    }

    /// The number for the next thing to write.
    pub fn number(&self) -> u64 {
        self.numbers.fetch_add(1, Ordering::Relaxed) + 1
    }

    fn session_path(&self) -> PathBuf {
        self.folder.join("session.json")
    }

    fn backup_path(&self, id: u64) -> PathBuf {
        self.folder.join("backups").join(format!("{id:016x}.txt"))
    }

    /// Writes unless something newer was written. Only one write happens at a
    /// time, so what is there afterwards is the newest.
    fn in_order(
        &self,
        id: u64,
        number: u64,
        write: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<()> {
        // A panic while writing a file leaves nothing behind that matters here.
        let mut written = self.written.lock().unwrap_or_else(PoisonError::into_inner);
        if written.get(&id).is_some_and(|&last| last >= number) {
            return Ok(());
        }
        write()?;
        written.insert(id, number);
        Ok(())
    }

    /// Reads the last session. One that cannot be read is put aside rather than
    /// written over, as it may be the only trace of what was open.
    pub fn load(&self) -> Session {
        let path = self.session_path();
        let Ok(source) = fs::read_to_string(&path) else {
            return Session::default();
        };
        match serde_json::from_str(&source) {
            Ok(session) => session,
            Err(_) => {
                let _ = fs::rename(&path, self.folder.join("session-damaged.json"));
                Session::default()
            }
        }
    }

    pub fn save(&self, session: &Session, number: u64) -> io::Result<()> {
        let source = serde_json::to_vec(session).map_err(io::Error::other)?;
        self.in_order(SESSION, number, || {
            write_atomically(&self.session_path(), &source)
        })
    }

    /// Keeps a copy of unsaved text.
    pub fn back_up(&self, id: u64, text: &Text, number: u64) -> io::Result<()> {
        self.in_order(id, number, || {
            write_atomically(&self.backup_path(id), text.to_string().as_bytes())
        })
    }

    pub fn backup(&self, id: u64) -> Option<Text> {
        let bytes = fs::read(self.backup_path(id)).ok()?;
        Some(Text::from(String::from_utf8_lossy(&bytes).into_owned()))
    }

    /// Removes a backup that is no longer needed.
    pub fn forget_backup(&self, id: u64, number: u64) -> io::Result<()> {
        self.in_order(id, number, || match fs::remove_file(self.backup_path(id)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        })
    }

    /// Backups that no session mentions, as a crash at a bad moment could
    /// leave behind. They are offered again rather than deleted.
    pub fn stray_backups(&self, session: &Session) -> Vec<u64> {
        let known: HashSet<u64> = session
            .documents
            .iter()
            .map(|document| document.id)
            .collect();
        let Ok(entries) = fs::read_dir(self.folder.join("backups")) else {
            return Vec::new();
        };
        let mut strays: Vec<u64> = entries
            .flatten()
            .filter_map(|entry| id_of(&entry.path()))
            .filter(|id| !known.contains(id))
            .collect();
        strays.sort_unstable();
        strays
    }
}

fn id_of(path: &Path) -> Option<u64> {
    let name = path.file_name()?.to_str()?.strip_suffix(".txt")?;
    u64::from_str_radix(name, 16).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_comes_back() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::new(folder.path().join("state"));
        assert_eq!(store.load(), Session::default());

        let text = Text::from("unsaved 👋\r\nnote");
        store.back_up(7, &text, 1).unwrap();
        let mut view = ViewState {
            document: 7,
            scroll: (1, 0.5),
            folds: vec![(0, 1)],
            ..ViewState::default()
        };
        let selections = Selections::new([Selection::new(8, 3), Selection::caret(text.len())], 1);
        view.keep_selections(&selections);
        let session = Session {
            documents: vec![DocumentState {
                id: 7,
                title: Some("Note 1".into()),
                has_backup: true,
                ..DocumentState::default()
            }],
            windows: vec![WindowState {
                bounds: Some([10.0, 20.0, 800.0, 600.0]),
                tabs: vec![TabState {
                    document: 7,
                    is_pinned: true,
                    follows: false,
                }],
                panes: vec![PaneState {
                    document: Some(7),
                    views: vec![view],
                }],
                ..WindowState::default()
            }],
            ..Session::default()
        };
        store.save(&session, 1).unwrap();
        let loaded = store.load();
        assert_eq!(loaded, session);
        assert_eq!(store.backup(7).unwrap(), text);
        let view = &loaded.windows[0].panes[0].views[0];
        assert_eq!(view.restored_selections(&text), selections);
        assert_eq!(view.restored_folds(&text).len(), 1);
        // A file that got shorter meanwhile.
        let short = Text::from("un");
        assert!(
            view.restored_selections(&short)
                .iter()
                .all(|s| s.end() <= 2)
        );
        assert!(view.restored_folds(&short).is_empty());

        store.back_up(9, &text, 1).unwrap();
        assert_eq!(store.stray_backups(&loaded), [9]);
        store.forget_backup(9, 2).unwrap();
        store.forget_backup(9, 3).unwrap();
        assert!(store.stray_backups(&loaded).is_empty());
    }

    #[test]
    fn what_is_older_never_replaces_what_is_newer() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::new(folder.path().to_owned());
        let text = |text: &str| Text::from(text);
        store.back_up(1, &text("new"), 5).unwrap();
        store.back_up(1, &text("old"), 4).unwrap();
        assert_eq!(store.backup(1).unwrap(), "new");
        // The document was saved, and a slow write from before comes in late.
        store.forget_backup(1, 7).unwrap();
        store.back_up(1, &text("late"), 6).unwrap();
        assert!(store.backup(1).is_none());
        store.back_up(1, &text("later"), 8).unwrap();
        assert_eq!(store.backup(1).unwrap(), "later");

        // The same from many threads at once.
        std::thread::scope(|scope| {
            for thread in 0..8_u64 {
                let store = store.clone();
                scope.spawn(move || {
                    for round in 0..20 {
                        let number = 100 + round * 8 + (thread * 5) % 8;
                        let text = Text::from(number.to_string());
                        store.back_up(2, &text, number).unwrap();
                    }
                });
            }
        });
        assert_eq!(store.backup(2).unwrap(), "259");
    }

    #[test]
    fn a_damaged_session_is_put_aside() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::new(folder.path().to_owned());
        fs::write(folder.path().join("session.json"), "{\"windows\": [").unwrap();
        assert_eq!(store.load(), Session::default());
        assert!(folder.path().join("session-damaged.json").exists());
        // Fields from another version are not a reason to lose the rest.
        fs::write(
            folder.path().join("session.json"),
            "{\"next_note\": 4, \"new\": 1}",
        )
        .unwrap();
        assert_eq!(store.load().next_note, 4);
    }

    #[test]
    fn remembering() {
        let mut list = vec![1, 2, 3];
        remember(&mut list, 3, 3);
        remember(&mut list, 4, 3);
        assert_eq!(list, [4, 3, 1]);
    }
}
