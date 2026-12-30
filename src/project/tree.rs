//! The file panel: a folder tree with one selected row.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub depth: usize,
    pub is_dir: bool,
}

pub struct Tree {
    pub root: PathBuf,
    pub rows: Vec<Entry>,
    pub selected: usize,
    pub top: usize, // first row on screen
    open: HashSet<PathBuf>,
}

impl Tree {
    pub fn new(root: PathBuf) -> Self {
        let mut t = Tree {
            root,
            rows: Vec::new(),
            selected: 0,
            top: 0,
            open: HashSet::new(),
        };
        t.refresh();
        t
    }

    /// Re-read the disk, keeping the same item selected if it still exists.
    pub fn refresh(&mut self) {
        let keep = self.rows.get(self.selected).map(|e| e.path.clone());
        self.rows.clear();
        let root = self.root.clone();
        self.list(&root, 0);
        self.selected = keep
            .and_then(|p| self.rows.iter().position(|e| e.path == p))
            .unwrap_or_else(|| self.selected.min(self.rows.len().saturating_sub(1)));
    }

    fn list(&mut self, dir: &Path, depth: usize) {
        let Ok(read) = fs::read_dir(dir) else { return };
        let mut items: Vec<(bool, String, PathBuf)> = read
            .flatten()
            .map(|e| {
                (
                    e.path().is_dir(),
                    e.file_name().to_string_lossy().into_owned(),
                    e.path(),
                )
            })
            .filter(|(_, name, _)| name != ".git")
            .collect();
        // Folders first, then by name ignoring case.
        items.sort_by_key(|(is_dir, name, _)| (!is_dir, name.to_lowercase()));
        for (is_dir, name, path) in items {
            let expand = is_dir && self.open.contains(&path);
            self.rows.push(Entry {
                path: path.clone(),
                name,
                depth,
                is_dir,
            });
            if expand {
                self.list(&path, depth + 1);
            }
        }
    }

    /// The folder a new item goes in: the selected folder if it is open,
    /// otherwise the folder that holds the selected item.
    pub fn target_dir(&self) -> PathBuf {
        match self.rows.get(self.selected) {
            Some(e) if e.is_dir && self.open.contains(&e.path) => e.path.clone(),
            Some(e) => e.path.parent().unwrap_or(&self.root).to_path_buf(),
            None => self.root.clone(),
        }
    }

    /// Create an empty file or a folder (plus any missing folders in `name`).
    /// Never overwrites something that already exists.
    pub fn create(&mut self, dir: &Path, name: &str, folder: bool) -> io::Result<PathBuf> {
        let relative = Path::new(name);
        if name.is_empty()
            || !relative
                .components()
                .all(|c| matches!(c, Component::Normal(_)))
        {
            return Err(io::Error::other(
                "use a plain name such as notes.txt or src/util.rs",
            ));
        }
        let path = dir.join(relative);
        if path.exists() {
            return Err(io::Error::other("that already exists"));
        }
        if folder {
            fs::create_dir_all(&path)?;
        } else {
            fs::create_dir_all(path.parent().unwrap_or(dir))?;
            fs::File::create_new(&path)?;
        }
        self.reveal(&path);
        Ok(path)
    }

    /// Open the folders leading to an item and select it.
    pub fn reveal(&mut self, path: &Path) {
        for parent in path.ancestors().skip(1).take_while(|p| *p != self.root) {
            self.open.insert(parent.to_path_buf());
        }
        self.refresh();
        if let Some(i) = self.rows.iter().position(|e| e.path == path) {
            self.selected = i;
        }
    }

    pub fn is_open(&self, path: &Path) -> bool {
        self.open.contains(path)
    }

    pub fn step(&mut self, delta: isize) {
        self.selected = self
            .selected
            .saturating_add_signed(delta)
            .min(self.rows.len().saturating_sub(1));
    }

    /// Enter: open or close a folder, or return the chosen file.
    pub fn activate(&mut self) -> Option<PathBuf> {
        let e = self.rows.get(self.selected)?;
        if !e.is_dir {
            return Some(e.path.clone());
        }
        let path = e.path.clone();
        if !self.open.remove(&path) {
            self.open.insert(path);
        }
        self.refresh();
        None
    }

    /// Left arrow: close this folder, or jump to the folder that holds this item.
    pub fn collapse(&mut self) {
        let Some(e) = self.rows.get(self.selected) else {
            return;
        };
        if e.is_dir && self.open.remove(&e.path.clone()) {
            self.refresh();
        } else if let Some(i) = self.rows[..self.selected]
            .iter()
            .rposition(|p| p.depth < e.depth)
        {
            self.selected = i;
        }
    }

    /// Backspace: show the folder above the current root.
    pub fn go_up(&mut self) {
        let Ok(full) = std::path::absolute(&self.root) else {
            return;
        };
        if let Some(parent) = full.parent() {
            *self = Tree::new(parent.to_path_buf());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_first_and_expand() {
        let dir = std::env::temp_dir().join(format!("rustease-tree-{}", std::process::id()));
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("src/a.rs"), "").unwrap();
        fs::write(dir.join("B.txt"), "").unwrap();
        let mut t = Tree::new(dir.clone());
        assert_eq!(
            t.rows.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            ["src", "B.txt"]
        );
        assert!(t.activate().is_none());
        t.step(1);
        assert_eq!(t.activate(), Some(dir.join("src").join("a.rs")));
        t.collapse(); // to parent
        t.collapse(); // close it
        assert_eq!(t.rows.len(), 2);
        let made = t.create(&dir, "new/deep/x.c", false).unwrap();
        assert_eq!(t.rows[t.selected].path, made);
        assert!(t.create(&dir, "B.txt", false).is_err());
        assert!(t.create(&dir, "../out", true).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
