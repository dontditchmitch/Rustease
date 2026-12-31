//! The text being edited, plus undo/redo and file load/save.

use std::io::{self, Write as _};
use std::{fs, path::Path};

pub type Line = Vec<char>;
pub type Pos = (usize, usize); // (row, column in characters)

struct Change {
    row: usize,
    old: Vec<Line>,
    new: Vec<Line>,
    before: Pos,
    after: Pos,
    group: u64, // changes with the same number are undone together
}

pub struct Buffer {
    pub lines: Vec<Line>,
    crlf: bool,
    undo: Vec<Change>,
    redo: Vec<Change>,
    saved_at: Option<usize>, // undo depth that matches the file on disk
    edits: u64,              // how many changes have been made
    group: Option<u64>,      // Some while edits are being grouped
}

impl Buffer {
    pub fn from_text(text: &str) -> Self {
        let crlf = text.contains("\r\n");
        let lines = text
            .split('\n')
            .map(|l| l.strip_suffix('\r').unwrap_or(l).chars().collect())
            .collect();
        Buffer {
            lines,
            crlf,
            undo: Vec::new(),
            redo: Vec::new(),
            saved_at: Some(0),
            edits: 0,
            group: None,
        }
    }

    pub fn open(path: &Path) -> io::Result<Self> {
        match fs::read_to_string(path) {
            Ok(t) => Ok(Self::from_text(&t)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::from_text("")),
            Err(e) => Err(e),
        }
    }

    pub fn text(&self) -> String {
        let eol = if self.crlf { "\r\n" } else { "\n" };
        self.lines
            .iter()
            .map(|l| l.iter().collect::<String>())
            .collect::<Vec<_>>()
            .join(eol)
    }

    pub fn save(&mut self, path: &Path) -> io::Result<()> {
        write_safely(path, self.text().as_bytes())?;
        self.saved_at = Some(self.undo.len());
        Ok(())
    }

    /// Take in changes another program made to the file. Undo can go back.
    pub fn reload(&mut self, path: &Path, cursor: Pos) {
        let Ok(text) = fs::read_to_string(path) else {
            return; // deleted or unreadable: keep what we have
        };
        if text == self.text() {
            return;
        }
        let fresh = Buffer::from_text(&text);
        self.crlf = fresh.crlf;
        self.replace(0, self.lines.len(), fresh.lines, cursor, (0, 0));
        self.saved_at = Some(self.undo.len());
    }

    pub fn dirty(&self) -> bool {
        self.saved_at != Some(self.undo.len())
    }

    /// Every edit goes through here: replace `count` lines at `row` with `new`.
    pub fn replace(&mut self, row: usize, count: usize, new: Vec<Line>, before: Pos, after: Pos) {
        let old = self
            .lines
            .splice(row..row + count, new.iter().cloned())
            .collect();
        if self.saved_at.is_some_and(|d| d > self.undo.len()) {
            self.saved_at = None; // the saved state was in the discarded redo history
        }
        self.redo.clear();
        self.edits += 1;
        self.undo.push(Change {
            group: self.group.unwrap_or(self.edits),
            row,
            old,
            new,
            before,
            after,
        });
    }

    /// Edits from here to `end_group` are one undo step.
    pub fn begin_group(&mut self) {
        self.group.get_or_insert(self.edits + 1);
    }

    pub fn end_group(&mut self) {
        self.group = None;
    }

    pub fn edits(&self) -> u64 {
        self.edits
    }

    pub fn undo(&mut self) -> Option<Pos> {
        let group = self.undo.last()?.group;
        let mut pos = None;
        while self.undo.last().is_some_and(|c| c.group == group) {
            let c = self.undo.pop()?;
            self.lines
                .splice(c.row..c.row + c.new.len(), c.old.iter().cloned());
            pos = Some(c.before);
            self.redo.push(c);
        }
        pos
    }

    pub fn redo(&mut self) -> Option<Pos> {
        let group = self.redo.last()?.group;
        let mut pos = None;
        while self.redo.last().is_some_and(|c| c.group == group) {
            let c = self.redo.pop()?;
            self.lines
                .splice(c.row..c.row + c.old.len(), c.new.iter().cloned());
            pos = Some(c.after);
            self.undo.push(c);
        }
        pos
    }

    /// Insert text (may contain newlines) and return where the cursor ends up.
    pub fn insert(&mut self, at: Pos, text: &str) -> Pos {
        let (row, col) = at;
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let mut new: Vec<Line> = text.split('\n').map(|s| s.chars().collect()).collect();
        let end = (
            row + new.len() - 1,
            if new.len() == 1 {
                col + new[0].len()
            } else {
                new[new.len() - 1].len()
            },
        );
        let line = &self.lines[row];
        new[0].splice(0..0, line[..col].iter().copied());
        new.last_mut().unwrap().extend_from_slice(&line[col..]);
        self.replace(row, 1, new, at, end);
        end
    }

    /// Delete the text between two positions (`from` must not be after `to`).
    pub fn delete(&mut self, from: Pos, to: Pos, cursor: Pos) {
        let mut line = self.lines[from.0][..from.1].to_vec();
        line.extend_from_slice(&self.lines[to.0][to.1..]);
        self.replace(from.0, to.0 - from.0 + 1, vec![line], cursor, from);
    }
}

/// Write a temporary file and rename it over the original, so that a save that
/// fails part way (a full disk, say) leaves the original as it was.
pub fn write_safely(path: &Path, data: &[u8]) -> io::Result<()> {
    // Write through a link rather than replacing it with a file.
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let old = fs::metadata(&path).ok();
    if old.is_some() {
        // Renaming would get past a read-only file, so ask first.
        fs::OpenOptions::new().write(true).open(&path)?;
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let temp = path.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    let written = fs::File::create(&temp).and_then(|mut file| {
        file.write_all(data)?;
        if let Some(old) = &old {
            file.set_permissions(old.permissions())?;
        }
        file.sync_all()
    });
    let result = match written {
        Ok(()) => fs::rename(&temp, &path).or_else(|_| fs::write(&path, data)),
        // No new files allowed in this folder: write the file directly.
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => fs::write(&path, data),
        Err(e) => Err(e),
    };
    let _ = fs::remove_file(&temp); // already gone if the rename worked
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saving_replaces_the_file_and_leaves_nothing_behind() {
        let dir = std::env::temp_dir().join(format!("rustease-save-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.txt");
        fs::write(&file, "old").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&file, fs::Permissions::from_mode(0o750)).unwrap();
            std::os::unix::fs::symlink(&file, dir.join("link")).unwrap();
            Buffer::from_text("new").save(&dir.join("link")).unwrap();
            assert!(dir.join("link").is_symlink());
            assert_eq!(
                fs::metadata(&file).unwrap().permissions().mode() & 0o777,
                0o750
            );
            fs::remove_file(dir.join("link")).unwrap();
        }
        Buffer::from_text("new").save(&file).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "new");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn edit_undo_redo() {
        let mut b = Buffer::from_text("ab\r\ncd");
        assert_eq!(b.insert((0, 1), "X\nY"), (1, 1));
        assert_eq!(b.text(), "aX\r\nYb\r\ncd");
        b.delete((0, 2), (1, 0), (1, 0));
        assert_eq!(b.text(), "aXYb\r\ncd");
        b.undo();
        b.undo();
        assert_eq!(b.text(), "ab\r\ncd");
        assert!(!b.dirty());
        b.redo();
        assert_eq!(b.text(), "aX\r\nYb\r\ncd");
        assert!(b.dirty());
    }
}
