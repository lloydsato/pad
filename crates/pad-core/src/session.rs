//! What is open, kept so that everything is back after a restart, a crash or a
//! power cut, unsaved text included.

use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::{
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
    pub is_pinned: bool,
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
    pub panes: Vec<PaneState>,
    pub active_pane: usize,
    pub is_split_down: bool,
    /// How much of the window the first pane gets.
    pub split: Option<f32>,
    pub sidebar: Option<String>,
    pub sidebar_width: Option<f32>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaneState {
    pub tabs: Vec<TabState>,
    pub active: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TabState {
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

impl TabState {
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
}

/// Remembers something as the most recent.
pub fn remember<T: PartialEq>(list: &mut Vec<T>, item: T, limit: usize) {
    list.retain(|other| *other != item);
    list.insert(0, item);
    list.truncate(limit);
}

/// Where the session and the backups of unsaved text are.
#[derive(Clone, Debug)]
pub struct Store {
    folder: PathBuf,
}

impl Store {
    pub fn new(folder: PathBuf) -> Self {
        Self { folder }
    }

    fn session_path(&self) -> PathBuf {
        self.folder.join("session.json")
    }

    fn backup_path(&self, id: u64) -> PathBuf {
        self.folder.join("backups").join(format!("{id:016x}.txt"))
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

    pub fn save(&self, session: &Session) -> io::Result<()> {
        let source = serde_json::to_vec(session).map_err(io::Error::other)?;
        write_atomically(&self.session_path(), &source)
    }

    /// Keeps a copy of unsaved text.
    pub fn back_up(&self, id: u64, text: &Text) -> io::Result<()> {
        write_atomically(&self.backup_path(id), text.to_string().as_bytes())
    }

    pub fn backup(&self, id: u64) -> Option<Text> {
        let bytes = fs::read(self.backup_path(id)).ok()?;
        Some(Text::from(String::from_utf8_lossy(&bytes).into_owned()))
    }

    pub fn forget_backup(&self, id: u64) {
        let _ = fs::remove_file(self.backup_path(id));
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
        store.back_up(7, &text).unwrap();
        let mut tab = TabState {
            document: 7,
            scroll: (1, 0.5),
            folds: vec![(0, 1)],
            ..TabState::default()
        };
        let selections = Selections::new([Selection::new(8, 3), Selection::caret(text.len())], 1);
        tab.keep_selections(&selections);
        let session = Session {
            documents: vec![DocumentState {
                id: 7,
                title: Some("Note 1".into()),
                has_backup: true,
                ..DocumentState::default()
            }],
            windows: vec![WindowState {
                bounds: Some([10.0, 20.0, 800.0, 600.0]),
                panes: vec![PaneState {
                    tabs: vec![tab],
                    active: 0,
                }],
                ..WindowState::default()
            }],
            ..Session::default()
        };
        store.save(&session).unwrap();
        let loaded = store.load();
        assert_eq!(loaded, session);
        assert_eq!(store.backup(7).unwrap(), text);
        let tab = &loaded.windows[0].panes[0].tabs[0];
        assert_eq!(tab.restored_selections(&text), selections);
        // A file that got shorter meanwhile.
        let short = Text::from("un");
        assert!(tab.restored_selections(&short).iter().all(|s| s.end() <= 2));

        store.back_up(9, &text).unwrap();
        assert_eq!(store.stray_backups(&loaded), [9]);
        store.forget_backup(9);
        store.forget_backup(9);
        assert!(store.stray_backups(&loaded).is_empty());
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
