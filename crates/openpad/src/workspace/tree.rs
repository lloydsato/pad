//! The contents of folders, read in the background and kept up to date.

use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
    time::SystemTime,
};

use gpui::{AppContext, Context};
use openpad_core::transform::natural_cmp;

use super::sidebar::Sidebar;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub name: String,
    pub is_folder: bool,
}

/// What was in a folder, and when that was.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Listing {
    nodes: Vec<Node>,
    changed: Option<SystemTime>,
    /// Why it could not be read.
    problem: Option<String>,
}

#[derive(Default)]
pub struct Tree {
    listings: HashMap<PathBuf, Listing>,
    pub expanded: BTreeSet<PathBuf>,
    is_checking: bool,
}

/// One line of the tree as it is shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TreeRow {
    Node {
        path: PathBuf,
        name: String,
        depth: usize,
        is_folder: bool,
        is_expanded: bool,
    },
    /// Something to say instead of contents.
    Note { text: String, depth: usize },
}

impl Tree {
    /// The rows below a folder, with everything that is expanded.
    pub fn rows(&self, root: &Path) -> Vec<TreeRow> {
        let mut rows = Vec::new();
        self.add_rows(root, 0, &mut rows);
        rows
    }

    fn add_rows(&self, folder: &Path, depth: usize, rows: &mut Vec<TreeRow>) {
        let Some(listing) = self.listings.get(folder) else {
            return;
        };
        if let Some(problem) = &listing.problem {
            rows.push(TreeRow::Note {
                text: problem.clone(),
                depth,
            });
        } else if listing.nodes.is_empty() {
            rows.push(TreeRow::Note {
                text: "Empty".to_owned(),
                depth,
            });
        }
        for node in &listing.nodes {
            let path = folder.join(&node.name);
            // Links can lead back to where they are.
            let is_expanded = node.is_folder && depth < 64 && self.expanded.contains(&path);
            rows.push(TreeRow::Node {
                path: path.clone(),
                name: node.name.clone(),
                depth,
                is_folder: node.is_folder,
                is_expanded,
            });
            if is_expanded {
                self.add_rows(&path, depth + 1, rows);
            }
        }
    }

    /// Keeps folders open that have another name now.
    pub fn moved(&mut self, moved: &dyn Fn(&Path) -> Option<PathBuf>) {
        self.expanded = std::mem::take(&mut self.expanded)
            .into_iter()
            .map(|path| moved(&path).unwrap_or(path))
            .collect();
    }

    /// Folders whose contents are on show.
    fn shown(&self, roots: &[PathBuf]) -> Vec<PathBuf> {
        let is_open = |path: &Path| {
            roots.iter().any(|root| {
                path.starts_with(root)
                    && path
                        .ancestors()
                        .take_while(|above| *above != root)
                        .all(|above| self.expanded.contains(above))
            })
        };
        let below = self.expanded.iter().filter(|path| is_open(path));
        let mut shown: Vec<PathBuf> = roots.iter().chain(below).cloned().collect();
        shown.sort();
        shown.dedup();
        shown
    }
}

/// Files that nobody wants to see.
fn is_clutter(name: &str) -> bool {
    matches!(
        name,
        ".git" | ".hg" | ".svn" | ".jj" | ".DS_Store" | "Thumbs.db" | "desktop.ini"
    )
}

fn changed(folder: &Path) -> Option<SystemTime> {
    std::fs::metadata(folder).ok()?.modified().ok()
}

fn read(folder: &Path) -> Listing {
    // Taken before reading: a change while reading is noticed next time.
    let changed = changed(folder);
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) => {
            return Listing {
                nodes: Vec::new(),
                changed,
                problem: Some(openpad_core::storage::explain(&error)),
            };
        }
    };
    let mut nodes: Vec<Node> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if is_clutter(&name) {
                return None;
            }
            let kind = entry.file_type().ok()?;
            let is_folder = if kind.is_symlink() {
                entry.path().is_dir()
            } else {
                kind.is_dir()
            };
            Some(Node { name, is_folder })
        })
        .collect();
    nodes.sort_by(|a, b| {
        b.is_folder
            .cmp(&a.is_folder)
            .then_with(|| natural_cmp(&a.name, &b.name))
            .then_with(|| a.name.cmp(&b.name))
    });
    Listing {
        nodes,
        changed,
        problem: None,
    }
}

impl Sidebar {
    /// Reads every folder on show again, or only the ones that changed.
    pub(super) fn read_folders(
        &mut self,
        only_changed: bool,
        roots: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        if only_changed && self.tree.is_checking {
            return;
        }
        let folders: Vec<(PathBuf, Option<Listing>)> = self
            .tree
            .shown(&roots)
            .into_iter()
            .map(|folder| {
                let known = self.tree.listings.get(&folder).cloned();
                (folder, known.filter(|_| only_changed))
            })
            .collect();
        if folders.is_empty() {
            return;
        }
        self.tree.is_checking = true;
        let work = cx.background_spawn(async move {
            folders
                .into_iter()
                .filter_map(|(folder, known)| {
                    if let Some(known) = &known
                        && known.changed.is_some()
                        && known.changed == changed(&folder)
                    {
                        return None;
                    }
                    let listing = read(&folder);
                    (known.as_ref() != Some(&listing)).then_some((folder, listing))
                })
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let changed = work.await;
            let _ = this.update(cx, |this, cx| {
                this.tree.is_checking = false;
                if !changed.is_empty() {
                    this.tree.listings.extend(changed);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Opens or closes a folder in the tree.
    pub(super) fn toggle_folder(&mut self, path: &Path, cx: &mut Context<Self>) {
        if self.tree.expanded.remove(path) {
            cx.notify();
            return;
        }
        self.tree.expanded.insert(path.to_owned());
        self.reload(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(tree: &Tree, root: &Path) -> Vec<String> {
        tree.rows(root)
            .into_iter()
            .map(|row| match row {
                TreeRow::Node { name, depth, .. } => format!("{}{name}", "  ".repeat(depth)),
                TreeRow::Note { text, depth } => format!("{}({text})", "  ".repeat(depth)),
            })
            .collect()
    }

    #[test]
    fn folders_come_first_and_numbers_count() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        for name in [
            "file10.txt",
            "file9.txt",
            "Beta.md",
            "alpha.md",
            ".env",
            ".DS_Store",
        ] {
            std::fs::write(root.join(name), "").unwrap();
        }
        std::fs::create_dir(root.join("src")).unwrap();
        std::fs::create_dir(root.join(".git")).unwrap();
        let mut tree = Tree::default();
        tree.listings.insert(root.to_owned(), read(root));
        assert_eq!(
            names(&tree, root),
            [
                "src",
                ".env",
                "alpha.md",
                "Beta.md",
                "file9.txt",
                "file10.txt"
            ]
        );

        tree.expanded.insert(root.join("src"));
        tree.listings
            .insert(root.join("src"), read(&root.join("src")));
        assert_eq!(names(&tree, root)[..2], ["src", "  (Empty)"]);
    }

    #[test]
    fn only_folders_on_show_are_read() {
        let mut tree = Tree::default();
        let root = PathBuf::from("/r");
        for path in ["/r/a", "/r/a/b", "/r/c/d", "/elsewhere"] {
            tree.expanded.insert(path.into());
        }
        // `/r/c` is closed, so what is open inside of it cannot be seen.
        let shown = tree.shown(&[root]);
        assert_eq!(
            shown,
            [Path::new("/r"), Path::new("/r/a"), Path::new("/r/a/b")]
        );
    }

    #[test]
    fn a_folder_that_is_gone_says_so() {
        let listing = read(Path::new("/this/does/not/exist"));
        assert!(listing.problem.is_some());
    }
}
