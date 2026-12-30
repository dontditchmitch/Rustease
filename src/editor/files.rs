//! Moving, renaming and deleting from the file panel.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use super::{short, Editor, Parked};
use crate::terminal::input::Key;
use crate::text::buffer::Buffer;
use crate::text::syntax::{self, Lang};

const TRASH: &str = "Trash";

pub(super) enum Ask {
    Move { from: PathBuf, to: String }, // `to` is relative to the main folder
    Delete(PathBuf),
    Project { dir: PathBuf, text: String }, // name of a new Cargo project
    Library { dir: PathBuf, c: bool, text: String }, // "add x" or "remove x"
    AddCrate { dir: PathBuf, name: String }, // offered after a failed build
}

/// Move or rename. A destination that is an existing folder means "into it".
/// Stays inside the main folder and never overwrites anything.
fn move_item(home: &Path, from: &Path, typed: &str) -> io::Result<PathBuf> {
    let relative = Path::new(typed.trim());
    if !relative
        .components()
        .all(|c| matches!(c, Component::Normal(_)))
    {
        return Err(io::Error::other(
            "give a place inside the main folder, such as game/src",
        ));
    }
    let name = from
        .file_name()
        .ok_or_else(|| io::Error::other("nothing selected"))?;
    let mut to = home.join(relative);
    let same = |a: &Path, b: &Path| matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y);
    if to.is_dir() && !same(&to, from) {
        to.push(name);
    }
    if to == from {
        return Ok(to);
    }
    if to.starts_with(from) {
        return Err(io::Error::other("a folder cannot be moved into itself"));
    }
    // Changing only upper/lower case "exists" on Windows but is fine.
    if to.exists() && !same(&to, from) {
        return Err(io::Error::other(
            "something with that name is already there",
        ));
    }
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::rename(from, &to)?;
    Ok(to)
}

fn in_trash(home: &Path, path: &Path) -> bool {
    path.starts_with(home.join(TRASH))
}

/// Move to the Trash folder; something already in the Trash is removed for good.
fn delete_item(home: &Path, path: &Path) -> io::Result<()> {
    if in_trash(home, path) {
        return if fs::symlink_metadata(path)?.is_dir() {
            fs::remove_dir_all(path)
        } else {
            fs::remove_file(path)
        };
    }
    let trash = home.join(TRASH);
    fs::create_dir_all(&trash)?;
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("nothing selected"))?
        .to_string_lossy();
    let mut to = trash.join(&*name);
    let mut n = 2;
    while to.exists() {
        to = trash.join(format!("{n}-{name}"));
        n += 1;
    }
    fs::rename(path, to)
}

/// Where `file` lives, relative to `item`, if it is that item or inside it.
fn inside(file: &Path, item: &Path) -> Option<PathBuf> {
    if file.as_os_str().is_empty() {
        return None;
    }
    let file = std::path::absolute(file).ok()?;
    file.strip_prefix(item).ok().map(Path::to_path_buf)
}

fn moved(to: &Path, rest: &Path) -> PathBuf {
    if rest.as_os_str().is_empty() {
        to.to_path_buf()
    } else {
        to.join(rest)
    }
}

/// Editing a one-line answer.
fn type_into(text: &mut String, key: Key) {
    match key {
        Key::Backspace => {
            text.pop();
        }
        Key::Char(c) => text.push(c),
        Key::Paste(s) => text.extend(s.chars().filter(|c| !c.is_control())),
        _ => {}
    }
}

impl Ask {
    pub(super) fn prompt(&self, home: &Path, unsaved: bool) -> String {
        match self {
            Ask::Project { text, .. } => {
                format!("New Cargo project name (--lib for a library): {text}")
            }
            Ask::Library { c: false, text, .. } => format!("Cargo: {text}"),
            Ask::Library { text, .. } => format!("C library: {text}"),
            Ask::AddCrate { name, .. } => {
                format!("Download and add the library `{name}` from crates.io? (y/n)")
            }
            Ask::Move { from, to } => {
                format!("Move/rename {} to: {to}", short(from, home).display())
            }
            Ask::Delete(path) => {
                let name = short(path, home).display();
                let warning = if unsaved {
                    " It has UNSAVED changes that will be lost."
                } else {
                    ""
                };
                if in_trash(home, path) {
                    format!("Delete {name} FOREVER?{warning} (y/n)")
                } else {
                    format!("Move {name} to Trash?{warning} (y/n)")
                }
            }
        }
    }
}

impl Editor {
    pub(super) fn ask_move(&mut self) {
        let Some(e) = self.tree.rows.get(self.tree.selected) else {
            return;
        };
        let to = e
            .path
            .strip_prefix(&self.home)
            .unwrap_or(&e.path)
            .display()
            .to_string();
        self.asking = Some(Ask::Move {
            from: e.path.clone(),
            to,
        });
    }

    pub(super) fn ask_delete(&mut self) {
        let Some(e) = self.tree.rows.get(self.tree.selected) else {
            return;
        };
        self.asking = Some(Ask::Delete(e.path.clone()));
    }

    pub(super) fn has_unsaved_in(&self, ask: &Ask) -> bool {
        let Ask::Delete(item) = ask else { return false };
        (self.buf.dirty() && inside(&self.path, item).is_some())
            || self
                .others
                .iter()
                .any(|o| o.buf.dirty() && inside(&o.path, item).is_some())
    }

    pub(super) fn handle_asking(&mut self, key: Key) {
        let Some(ask) = self.asking.take() else {
            return;
        };
        match ask {
            Ask::Project { dir, mut text } => match key {
                Key::Esc => {}
                Key::Enter => self.new_project(dir, &text),
                key => {
                    type_into(&mut text, key);
                    self.asking = Some(Ask::Project { dir, text });
                }
            },
            Ask::Library { dir, c, mut text } => match key {
                Key::Esc => {}
                Key::Enter => self.library_command(dir, c, &text),
                key => {
                    type_into(&mut text, key);
                    self.asking = Some(Ask::Library { dir, c, text });
                }
            },
            Ask::AddCrate { dir, name } => {
                if matches!(key, Key::Char('y' | 'Y')) {
                    self.library_command(dir, false, &format!("add {name}"));
                } else {
                    self.message = "Nothing added".into();
                }
            }
            Ask::Delete(path) => {
                if matches!(key, Key::Char('y' | 'Y')) {
                    self.delete(&path);
                } else {
                    self.message = "Nothing deleted".into();
                }
            }
            Ask::Move { from, mut to } => {
                match key {
                    Key::Esc => return,
                    Key::Enter => return self.rename(&from, &to),
                    key => type_into(&mut to, key),
                }
                self.asking = Some(Ask::Move { from, to });
            }
        }
    }

    fn rename(&mut self, from: &Path, typed: &str) {
        // Language servers hold their project folder open, which blocks moving it on Windows.
        self.servers.restart();
        match move_item(&self.home, from, typed) {
            Ok(to) => {
                // Open files follow, so saving does not recreate the old one.
                if let Some(rest) = inside(&self.path, from) {
                    self.path = moved(&to, &rest);
                    self.lang = syntax::detect(&self.path.to_string_lossy());
                }
                for o in &mut self.others {
                    if let Some(rest) = inside(&o.path, from) {
                        o.path = moved(&to, &rest);
                    }
                }
                self.tree.reveal(&to);
                self.message = format!("Moved to {}", short(&to, &self.home).display());
            }
            Err(e) => self.message = format!("Could not move: {e}"),
        }
    }

    fn delete(&mut self, path: &Path) {
        self.servers.restart();
        let forever = in_trash(&self.home, path);
        if let Err(e) = delete_item(&self.home, path) {
            self.message = format!("Could not delete: {e}");
            return;
        }
        self.others.retain(|o| inside(&o.path, path).is_none());
        if inside(&self.path, path).is_some() {
            // Close it and show another open file, if there is one.
            let next = self.others.pop().unwrap_or_else(|| Parked {
                buf: Buffer::from_text(""),
                path: PathBuf::new(),
                cur: (0, 0),
                top: 0,
                left: 0,
            });
            self.buf = next.buf;
            self.path = next.path;
            self.lang = if self.path.as_os_str().is_empty() {
                Lang::Plain
            } else {
                syntax::detect(&self.path.to_string_lossy())
            };
            (self.top, self.left) = (next.top, next.left);
            self.anchor = None;
            self.column = None;
            self.set_cursor(next.cur);
        }
        self.tree.refresh();
        self.message = if forever {
            "Deleted".into()
        } else {
            "Moved to the Trash folder".into()
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn move_and_delete_keep_open_files_right() {
        let home = std::env::temp_dir().join(format!("rustease-files-{}", std::process::id()));
        fs::create_dir_all(home.join("a")).unwrap();
        fs::create_dir_all(home.join("b")).unwrap();
        fs::write(home.join("a/x.txt"), "x").unwrap();
        fs::write(home.join("b/x.txt"), "other").unwrap();

        assert!(move_item(&home, &home.join("a/x.txt"), "b").is_err()); // no overwrite
        assert!(move_item(&home, &home.join("a"), "a/inner").is_err());
        assert!(move_item(&home, &home.join("a"), "../out").is_err());

        let mut e = Editor::blank(home.clone(), true);
        e.path = home.join("a/x.txt");
        e.rename(&home.join("a"), "b");
        assert_eq!(e.path, home.join("b/a/x.txt"));

        e.delete(&home.join("b/a"));
        assert!(e.path.as_os_str().is_empty());
        assert!(home.join("Trash/a/x.txt").exists());
        e.delete(&home.join("Trash/a"));
        assert!(!home.join("Trash/a").exists());
        fs::remove_dir_all(home).unwrap();
    }
}
