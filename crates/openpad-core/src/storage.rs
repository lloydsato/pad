//! Reading and writing files without losing anything.

use std::{
    fs,
    io::{self, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{Arc, PoisonError, RwLock, RwLockReadGuard},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use crate::{
    document::SavePoint,
    editor_config::Wishes,
    encoding::{self, Encoding},
    line_ending::LineEnding,
    text::Text,
    transform::{Digest, digest},
};

/// Enough about a file on disk to notice that someone else changed it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    modified: Option<SystemTime>,
    length: u64,
}

impl Stamp {
    /// `None` if the file is not there.
    pub fn of(path: &Path) -> Option<Self> {
        let metadata = fs::metadata(path).ok()?;
        Some(Self {
            modified: metadata.modified().ok(),
            length: metadata.len(),
        })
    }

    pub fn length(&self) -> u64 {
        self.length
    }

    /// When it was changed, counted from 1970.
    pub fn nanoseconds(&self) -> u128 {
        self.modified
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .unwrap_or_default()
            .as_nanos()
    }
}

/// A file as it was read.
#[derive(Clone, Debug)]
pub struct Loaded {
    pub text: Text,
    pub encoding: Encoding,
    /// Some of it does not make sense in this encoding.
    pub has_errors: bool,
    pub stamp: Option<Stamp>,
    pub is_binary: bool,
    pub is_read_only: bool,
    /// What the project it belongs to asks for.
    pub wishes: Wishes,
}

/// Reads a file to work on it, along with the `.editorconfig` files that apply
/// to it if they are to be followed.
pub fn open(path: &Path, encoding: Option<Encoding>, follows: bool) -> io::Result<Loaded> {
    let wishes = if follows {
        Wishes::of(path)
    } else {
        Wishes::default()
    };
    // Unicode can be told from the file itself, with more certainty.
    let wished = wishes.encoding.filter(|encoding| !encoding.is_unicode());
    let loaded = load(path, encoding.or(wished))?;
    Ok(Loaded { wishes, ..loaded })
}

/// Reads a file, working out its encoding unless one is given.
pub fn load(path: &Path, encoding: Option<Encoding>) -> io::Result<Loaded> {
    let metadata = fs::metadata(path)?;
    if metadata.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::IsADirectory,
            "This is a folder",
        ));
    }
    // Taken before reading: if the file changes meanwhile, the next check will
    // say so.
    let stamp = Stamp::of(path);
    let bytes = fs::read(path)?;
    let decoded = match encoding {
        Some(encoding) => encoding.decode(&bytes),
        None => Encoding::detect(&bytes),
    };
    Ok(Loaded {
        text: Text::from(decoded.text),
        encoding: decoded.encoding,
        has_errors: decoded.lossy,
        stamp,
        is_binary: encoding::looks_binary(&bytes),
        is_read_only: metadata.permissions().readonly(),
        wishes: Wishes::default(),
    })
}

/// What is known about a file that is about to be written over.
#[derive(Clone, Debug)]
pub struct Known {
    /// How it was when it was read or written last.
    pub stamp: Option<Stamp>,
    /// What was in it then.
    pub text: Text,
}

impl Known {
    /// Refuses if another app wrote to the file since then.
    pub fn check(&self, path: &Path, encoding: Encoding) -> Result<(), SaveError> {
        let there = Stamp::of(path);
        if there.is_none() || there == self.stamp {
            return Ok(());
        }
        // Some disks change the time of a file on their own.
        let is_same = |encoding| load(path, encoding).is_ok_and(|file| file.text == self.text);
        if is_same(Some(encoding)) || is_same(None) {
            Ok(())
        } else {
            Err(SaveError::Changed)
        }
    }
}

#[derive(Debug)]
pub enum SaveError {
    Io(io::Error),
    /// Another app wrote to the file in the meantime.
    Changed,
    /// These characters do not exist in the chosen encoding.
    CannotEncode {
        encoding: Encoding,
        /// Offsets of the first few.
        offsets: Vec<usize>,
        count: usize,
    },
}

impl From<io::Error> for SaveError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl std::fmt::Display for SaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => f.write_str(&explain(error)),
            Self::Changed => f.write_str("Another app changed the file in the meantime"),
            Self::CannotEncode {
                encoding, count, ..
            } => write!(
                f,
                "{} cannot be saved as {}",
                crate::editor::count(*count, "character", "characters"),
                encoding.name()
            ),
        }
    }
}

impl std::error::Error for SaveError {}

/// What went wrong, in words that say what to do about it.
pub fn explain(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::NotFound => "The file is not there any more".into(),
        io::ErrorKind::PermissionDenied => "You do not have permission to do this".into(),
        io::ErrorKind::StorageFull => "The disk is full".into(),
        io::ErrorKind::ReadOnlyFilesystem => "This disk cannot be written to".into(),
        io::ErrorKind::IsADirectory => "This is a folder, not a file".into(),
        io::ErrorKind::ResourceBusy | io::ErrorKind::ExecutableFileBusy => {
            "Another app is using this file".into()
        }
        _ => {
            let message = error.to_string();
            match message.find(" (os error") {
                Some(at) => message[..at].to_owned(),
                None => message,
            }
        }
    }
}

/// Writes a document. Returns the bytes as well, for keeping a version.
///
/// The file is overwritten rather than replaced, which keeps everything else
/// about it: owner, permissions, Finder tags, links to it. The price is a short
/// moment in which it is incomplete, so a copy of unsaved text has to be safe
/// elsewhere before this is called.
pub fn save(path: &Path, point: &SavePoint) -> Result<(Stamp, Vec<u8>), SaveError> {
    save_to(path, point, true)
}

/// The same for a file that has to be there. One that was renamed or deleted in
/// the meantime does not come back.
pub fn save_over(path: &Path, point: &SavePoint) -> Result<(Stamp, Vec<u8>), SaveError> {
    save_to(path, point, false)
}

fn save_to(path: &Path, point: &SavePoint, create: bool) -> Result<(Stamp, Vec<u8>), SaveError> {
    let encoded = point.encoding.encode(&point.text.to_string());
    if !encoded.unmappable.is_empty() {
        return Err(SaveError::CannotEncode {
            encoding: point.encoding,
            count: encoded.unmappable.len(),
            offsets: encoded
                .unmappable
                .iter()
                .take(100)
                .map(|(offset, _)| *offset)
                .collect(),
        });
    }
    write_through(path, &encoded.bytes, create)?;
    let stamp = Stamp::of(path)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "The file vanished while saving"))?;
    Ok((stamp, encoded.bytes))
}

fn write_through(path: &Path, bytes: &[u8], create: bool) -> io::Result<()> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| create && !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(create)
        .truncate(false)
        .open(path)?;
    // What goes past the old end is written first. That is the part that needs
    // new space, so if the disk is full the file is still as it was.
    let old_length = file.metadata()?.len();
    let (over, beyond) = bytes.split_at(bytes.len().min(old_length as usize));
    if !beyond.is_empty() {
        file.seek(SeekFrom::Start(old_length))?;
        if let Err(error) = file.write_all(beyond).and_then(|()| file.sync_data()) {
            file.set_len(old_length)?;
            return Err(error);
        }
    }
    file.rewind()?;
    file.write_all(over)?;
    file.set_len(bytes.len() as u64)?;
    file.sync_all()
}

/// Where a file really is, whatever links lead there. It has to exist.
pub fn real_path(path: &Path) -> io::Result<PathBuf> {
    let real = fs::canonicalize(path)?;
    // Some names only work the long way, such as those with a dot at the end.
    #[cfg(windows)]
    if let Some(short) = real.to_str().and_then(without_prefix)
        && fs::canonicalize(&short).is_ok_and(|same| same == real)
    {
        return Ok(short.into());
    }
    Ok(real)
}

/// Windows answers with `\\?\C:\notes` when it is asked where `C:\notes` is.
/// Nobody writes it like that, and not every program understands it.
#[cfg(any(windows, test))]
fn without_prefix(path: &str) -> Option<String> {
    let path = path.strip_prefix(r"\\?\")?;
    if let Some(share) = path.strip_prefix(r"UNC\") {
        return Some(format!(r"\\{share}"));
    }
    path.as_bytes().get(1).filter(|&&byte| byte == b':')?;
    Some(path.to_owned())
}

/// Replaces a file in one step, for OpenPad++'s own files: whoever reads it sees the
/// old contents or the new, never half.
pub fn write_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    // A link stays one. Many people keep their settings elsewhere that way.
    let target = fs::canonicalize(path);
    let path = target.as_deref().unwrap_or(path);
    let parent = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(bytes)?;
    if let Ok(metadata) = fs::metadata(path) {
        file.as_file().set_permissions(metadata.permissions())?;
    }
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

/// Older versions of files, kept each time one is saved.
#[derive(Clone, Debug)]
pub struct Versions {
    root: PathBuf,
    /// Deleting all of them waits for the ones that are just being written, and
    /// the other way round. Every copy of this shares it.
    in_use: Arc<RwLock<()>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    pub time: SystemTime,
    pub length: u64,
    pub path: PathBuf,
}

/// Larger files are not worth keeping copies of.
const VERSION_LIMIT: usize = 8 << 20;
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

impl Versions {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            in_use: Arc::default(),
        }
    }

    fn stay(&self) -> RwLockReadGuard<'_, ()> {
        self.in_use.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn folder(&self, path: &Path) -> PathBuf {
        let name = digest(path.to_string_lossy().as_bytes(), Digest::Sha256);
        self.root.join(&name[..32])
    }

    /// Keeps a copy, unless it is the same as the last one.
    pub fn record(&self, path: &Path, bytes: &[u8], now: SystemTime) -> io::Result<()> {
        if bytes.len() > VERSION_LIMIT {
            return Ok(());
        }
        self.add(path, bytes, now)
    }

    fn add(&self, path: &Path, bytes: &[u8], now: SystemTime) -> io::Result<()> {
        let _stay = self.stay();
        let folder = self.folder(path);
        let versions = self.list(path);
        if let Some(last) = versions.first()
            && last.length == bytes.len() as u64
            && fs::read(&last.path).is_ok_and(|old| old == bytes)
        {
            return Ok(());
        }
        fs::create_dir_all(&folder)?;
        // So that someone looking around in here can tell what is what.
        let label = folder.join("path.txt");
        if !label.exists() {
            fs::write(label, path.to_string_lossy().as_bytes())?;
        }
        let stamp = now
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        write_atomically(&folder.join(format!("{stamp}.version")), bytes)?;
        // One that stays too long does no harm.
        for version in surplus(&self.list(path), now) {
            let _ = fs::remove_file(&version.path);
        }
        Ok(())
    }

    /// Keeps a copy of what is in a file, before it is written over.
    pub fn record_file(&self, path: &Path) -> io::Result<()> {
        if fs::metadata(path)?.len() > VERSION_LIMIT as u64 {
            return Ok(());
        }
        self.keep(path)
    }

    /// The same, however large the file is. For changes that nothing else can
    /// undo.
    pub fn keep(&self, path: &Path) -> io::Result<()> {
        let metadata = fs::metadata(path)?;
        if metadata.len() == 0 {
            return Ok(());
        }
        let bytes = fs::read(path)?;
        // As old as the file is, but after the versions there are already.
        let written = metadata.modified().unwrap_or(UNIX_EPOCH);
        let time = match self.list(path).first() {
            Some(last) => written.max(last.time + Duration::from_millis(1)),
            None => written,
        };
        self.add(path, &bytes, time)
    }

    /// The versions of a file, newest first.
    pub fn list(&self, path: &Path) -> Vec<Version> {
        let Ok(entries) = fs::read_dir(self.folder(path)) else {
            return Vec::new();
        };
        let mut versions: Vec<Version> = entries
            .flatten()
            .filter_map(|entry| {
                let path = entry.path();
                let stamp = path.file_name()?.to_str()?.strip_suffix(".version")?;
                let millis: u64 = stamp.parse().ok()?;
                Some(Version {
                    time: UNIX_EPOCH + Duration::from_millis(millis),
                    length: entry.metadata().ok()?.len(),
                    path,
                })
            })
            .collect();
        versions.sort_by_key(|version| std::cmp::Reverse(version.time));
        versions
    }

    /// Carries the versions along when a file is renamed.
    pub fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        let _stay = self.stay();
        let (old, new) = (self.folder(from), self.folder(to));
        if !old.exists() || new.exists() {
            return Ok(());
        }
        fs::rename(&old, &new)?;
        fs::write(new.join("path.txt"), to.to_string_lossy().as_bytes())
    }

    pub fn forget(&self, path: &Path) -> io::Result<()> {
        remove_folder(&self.folder(path))
    }

    /// How much room all of them take up, in bytes.
    pub fn size(&self) -> u64 {
        let files = |folder: &Path| fs::read_dir(folder).into_iter().flatten().flatten();
        files(&self.root)
            .flat_map(|folder| files(&folder.path()))
            .filter(|file| {
                file.path()
                    .extension()
                    .is_some_and(|ending| ending == "version")
            })
            .filter_map(|file| Some(file.metadata().ok()?.len()))
            .sum()
    }

    /// Deletes every version of every file.
    pub fn clear(&self) -> io::Result<()> {
        let _alone = self.in_use.write().unwrap_or_else(PoisonError::into_inner);
        remove_folder(&self.root)
    }
}

fn remove_folder(folder: &Path) -> io::Result<()> {
    match fs::remove_dir_all(folder) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// Which versions to let go of: everything from the last day stays, then one a
/// day for a month, then one a week, and never more than 200.
fn surplus(versions: &[Version], now: SystemTime) -> Vec<&Version> {
    let mut kept_slot = None;
    let mut kept = 0;
    versions
        .iter()
        .filter(|version| {
            let age = now.duration_since(version.time).unwrap_or_default();
            let days = age.as_secs() / DAY.as_secs();
            let slot = match days {
                0 => None,
                1..=30 => Some(days),
                _ => Some(1000 + days / 7),
            };
            let is_surplus = (slot.is_some() && slot == kept_slot) || kept >= 200;
            if !is_surplus {
                kept_slot = slot;
                kept += 1;
            }
            is_surplus
        })
        .collect()
}

/// Options for tidying a document as it is saved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tidy {
    pub trim_trailing: bool,
    pub final_newline: bool,
}

/// The edits that tidy a document up.
pub fn tidy(text: &Text, line_ending: LineEnding, options: Tidy) -> Vec<crate::Edit> {
    let mut edits = if options.trim_trailing {
        crate::editor::trailing_blanks(text)
    } else {
        Vec::new()
    };
    let last = text.line(text.last_line());
    if options.final_newline && !text.is_empty() && !last.trim().is_empty() {
        edits.push(crate::Edit::insert(text.len(), line_ending.as_str()));
    }
    edits
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::Document;

    fn write(path: &Path, text: &str) {
        fs::write(path, text).unwrap();
    }

    #[test]
    fn paths_are_written_like_people_do() {
        for (given, expected) in [
            (r"\\?\C:\notes\a.txt", Some(r"C:\notes\a.txt")),
            (r"\\?\UNC\server\share\a.txt", Some(r"\\server\share\a.txt")),
            (r"\\?\Volume{26a21bda}\a.txt", None),
            (r"\\?\é", None),
            (r"C:\notes", None),
            ("/home", None),
        ] {
            assert_eq!(without_prefix(given).as_deref(), expected);
        }
        let folder = tempfile::tempdir().unwrap();
        let path = real_path(folder.path()).unwrap();
        assert!(!path.to_str().unwrap().starts_with(r"\\?\"));
        assert!(real_path(&path.join("missing")).is_err());
        // On Windows, this name only works the long way.
        let odd = fs::canonicalize(&path).unwrap().join("odd.");
        write(&odd, "a");
        assert_eq!(fs::read_to_string(real_path(&odd).unwrap()).unwrap(), "a");
    }

    #[test]
    fn saving_keeps_what_belongs_to_the_file() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("script.sh");
        write(&path, "a much longer text than the one that replaces it\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
            fs::set_permissions(&path, fs::Permissions::from_mode(0o754)).unwrap();
            let inode = fs::metadata(&path).unwrap().ino();
            let link = folder.path().join("link");
            symlink(&path, &link).unwrap();
            let document = Document::plain("short\r\n");
            save(&link, &document.save_point()).unwrap();
            let metadata = fs::metadata(&path).unwrap();
            assert_eq!(metadata.permissions().mode() & 0o777, 0o754);
            assert_eq!(metadata.ino(), inode);
            assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
            assert_eq!(fs::read(&path).unwrap(), b"short\r\n");
        }
    }

    #[test]
    fn saving_longer_shorter_and_new_files() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("new/folder/a.txt");
        for text in ["abc", "abcdefgh", "xy", "", "z\n"] {
            save(&path, &Document::plain(text).save_point()).unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), text);
        }
    }

    #[test]
    fn a_file_that_is_gone_only_comes_back_if_it_should() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("gone/a.txt");
        let point = Document::plain("new").save_point();
        let result = save_over(&path, &point);
        assert!(
            matches!(result, Err(SaveError::Io(error)) if error.kind() == io::ErrorKind::NotFound)
        );
        assert!(!path.parent().unwrap().exists());
        save(&path, &point).unwrap();
        save_over(&path, &Document::plain("newer").save_point()).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "newer");
    }

    #[test]
    fn versions_can_be_deleted_while_others_are_written() {
        let folder = tempfile::tempdir().unwrap();
        let versions = Versions::new(folder.path().join("versions"));
        std::thread::scope(|scope| {
            for writer in 0..4 {
                let versions = versions.clone();
                scope.spawn(move || {
                    for number in 0..120_u32 {
                        let path = PathBuf::from(format!("/{writer}/{}.txt", number % 3));
                        let time = UNIX_EPOCH + Duration::from_secs(number.into());
                        versions.record(&path, &number.to_le_bytes(), time).unwrap();
                    }
                });
            }
            for _ in 0..200 {
                versions.clear().unwrap();
                std::thread::sleep(Duration::from_micros(200));
            }
        });
        versions.clear().unwrap();
        assert_eq!(versions.size(), 0);
    }

    #[test]
    fn what_cannot_be_encoded_is_refused_before_touching_the_file() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.txt");
        write(&path, "old");
        let mut document = Document::plain("a 日 b");
        document.set_encoding("windows-1252".parse().unwrap());
        let error = save(&path, &document.save_point()).unwrap_err();
        assert_eq!(
            error.to_string(),
            "1 character cannot be saved as windows-1252"
        );
        assert_eq!(fs::read(&path).unwrap(), b"old");
    }

    #[test]
    fn a_changed_file_has_another_stamp() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.txt");
        assert_eq!(Stamp::of(&path), None);
        write(&path, "a");
        let loaded = load(&path, None).unwrap();
        assert_eq!(loaded.stamp, Stamp::of(&path));
        write(&path, "ab");
        assert_ne!(loaded.stamp, Stamp::of(&path));
        assert!(load(folder.path(), None).is_err());
        assert!(load(&folder.path().join("none"), None).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn replacing_a_file_keeps_links_and_permissions() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let folder = tempfile::tempdir().unwrap();
        let (real, link) = (folder.path().join("real"), folder.path().join("link"));
        write(&real, "old");
        fs::set_permissions(&real, fs::Permissions::from_mode(0o640)).unwrap();
        symlink(&real, &link).unwrap();
        write_atomically(&link, b"new").unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(fs::read(&real).unwrap(), b"new");
        let mode = fs::metadata(&real).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o640);
    }

    #[test]
    fn what_others_wrote_is_not_written_over() {
        let folder = tempfile::tempdir().unwrap();
        let path = &folder.path().join("a.txt");
        write(path, "mine");
        let known = Known {
            stamp: Stamp::of(path),
            text: Text::from("mine"),
        };
        let utf8 = Encoding::Utf8;
        known.check(path, utf8).unwrap();
        // The same text with another time is no change.
        let file = fs::File::options().write(true).open(path).unwrap();
        file.set_modified(UNIX_EPOCH).unwrap();
        known.check(path, utf8).unwrap();
        write(path, "theirs");
        let refused = known.check(path, utf8);
        assert!(matches!(refused, Err(SaveError::Changed)));
        // There is nothing to lose in a file that is gone.
        fs::remove_file(path).unwrap();
        known.check(path, utf8).unwrap();
    }

    #[test]
    fn what_is_written_over_is_kept() {
        let folder = tempfile::tempdir().unwrap();
        let versions = Versions::new(folder.path().join("versions"));
        let path = &folder.path().join("a.txt");
        write(path, "");
        versions.record_file(path).unwrap();
        assert!(versions.list(path).is_empty());
        write(path, "from the start");
        let long_ago = UNIX_EPOCH + DAY;
        let file = fs::File::options().write(true).open(path).unwrap();
        file.set_modified(long_ago).unwrap();
        versions.record_file(path).unwrap();
        assert_eq!(versions.list(path)[0].time, long_ago);
        versions
            .record(path, b"saved", UNIX_EPOCH + DAY * 9)
            .unwrap();
        // An old file that came back is still the newest version.
        versions.record_file(path).unwrap();
        let list = versions.list(path);
        let texts = list.iter().map(|it| fs::read_to_string(&it.path).unwrap());
        let texts: Vec<String> = texts.collect();
        assert_eq!(texts, ["from the start", "saved", "from the start"]);
    }

    #[test]
    fn versions_are_kept_and_thinned_out() {
        let folder = tempfile::tempdir().unwrap();
        let versions = Versions::new(folder.path().join("versions"));
        let path = Path::new("/somewhere/notes.txt");
        let now = UNIX_EPOCH + DAY * 20_000;
        for (days, text) in [
            (90, "a"),
            (89, "b"),
            (60, "c"),
            (3, "d"),
            (0, "e"),
            (0, "e"),
        ] {
            let noon = now - DAY * days;
            versions.record(path, text.as_bytes(), noon).unwrap();
        }
        // Two on one old day count as one; the newer stays.
        let later = now - DAY * 3 + Duration::from_secs(60);
        versions.record(path, b"d2", later).unwrap();
        versions
            .record(path, b"f", now + Duration::from_secs(60))
            .unwrap();
        let kept: Vec<String> = versions
            .list(path)
            .iter()
            .map(|version| fs::read_to_string(&version.path).unwrap())
            .collect();
        assert_eq!(kept, ["f", "e", "d2", "c", "b"]);

        let renamed = Path::new("/somewhere/else.txt");
        versions.rename(path, renamed).unwrap();
        assert!(versions.list(path).is_empty());
        assert_eq!(versions.list(renamed).len(), 5);
        versions.forget(renamed).unwrap();
        assert!(versions.list(renamed).is_empty());
    }

    #[test]
    fn tidying_while_saving() {
        let text = Text::from("a  \n\tb\t\nc");
        let mut tidied = text.clone();
        let options = Tidy {
            trim_trailing: true,
            final_newline: true,
        };
        crate::Transaction::new(tidy(&text, LineEnding::Lf, options)).apply(&mut tidied);
        assert_eq!(tidied, "a\n\tb\nc\n");
        assert!(tidy(&tidied, LineEnding::Lf, options).is_empty());
        assert!(tidy(&Text::new(), LineEnding::Lf, options).is_empty());
    }
}
