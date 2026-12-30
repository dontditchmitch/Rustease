//! The text being edited, plus undo/redo and file load/save.

use std::{fs, io, path::Path};

pub type Line = Vec<char>;
pub type Pos = (usize, usize); // (row, column in characters)

struct Change {
    row: usize,
    old: Vec<Line>,
    new: Vec<Line>,
    before: Pos,
    after: Pos,
}

pub struct Buffer {
    pub lines: Vec<Line>,
    crlf: bool,
    undo: Vec<Change>,
    redo: Vec<Change>,
    saved_at: Option<usize>, // undo depth that matches the file on disk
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
        fs::write(path, self.text())?;
        self.saved_at = Some(self.undo.len());
        Ok(())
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
        self.undo.push(Change {
            row,
            old,
            new,
            before,
            after,
        });
    }

    pub fn undo(&mut self) -> Option<Pos> {
        let c = self.undo.pop()?;
        self.lines
            .splice(c.row..c.row + c.new.len(), c.old.iter().cloned());
        let pos = c.before;
        self.redo.push(c);
        Some(pos)
    }

    pub fn redo(&mut self) -> Option<Pos> {
        let c = self.redo.pop()?;
        self.lines
            .splice(c.row..c.row + c.old.len(), c.new.iter().cloned());
        let pos = c.after;
        self.undo.push(c);
        Some(pos)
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

#[cfg(test)]
mod tests {
    use super::*;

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
