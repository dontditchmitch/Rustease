//! Selections, the clipboard, block edits, multiple cursors and the mouse.

use std::io::Write as _;

use super::{col_at, is_makefile, screen_x, tab, vi, width, Editor};
use crate::terminal;
use crate::terminal::input::{Key, Mouse};
use crate::text::buffer::{Line, Pos};
use crate::text::syntax::Lang;

fn to_lines(text: &str) -> Vec<Line> {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .split('\n')
        .map(|l| l.chars().collect())
        .collect()
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let mut n = [0u8; 3];
        n[..chunk.len()].copy_from_slice(chunk);
        let v = u32::from_be_bytes([0, n[0], n[1], n[2]]);
        for i in 0..4 {
            out.push(if i <= chunk.len() {
                T[(v >> (18 - 6 * i) & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    out
}

impl Editor {
    /// The selected range, start first.
    pub(super) fn selection(&self) -> Option<(Pos, Pos)> {
        let a = self.anchor?;
        let (from, mut to) = (a.min(self.cur), a.max(self.cur));
        match self.vi.mode {
            // Vi's visual modes include the character under the cursor.
            vi::Mode::Visual => to.1 = (to.1 + 1).min(self.buf.lines[to.0].len()),
            vi::Mode::Lines => {
                let end = (to.0, self.buf.lines[to.0].len());
                return Some(((from.0, 0), end));
            }
            _ => {}
        }
        (from != to).then_some((from, to))
    }

    /// Replace the selection with `text` as a single undo step.
    pub(super) fn replace_selection(&mut self, from: Pos, to: Pos, text: &str) {
        let mut new = to_lines(text);
        let end = (
            from.0 + new.len() - 1,
            new[new.len() - 1].len() + if new.len() == 1 { from.1 } else { 0 },
        );
        new[0].splice(0..0, self.buf.lines[from.0][..from.1].iter().copied());
        new.last_mut()
            .unwrap()
            .extend_from_slice(&self.buf.lines[to.0][to.1..]);
        self.buf
            .replace(from.0, to.0 - from.0 + 1, new, self.cur, end);
        self.anchor = None;
        self.set_cursor(end);
    }

    pub(super) fn selected_text(&self) -> Option<String> {
        let (from, to) = self.selection()?;
        let mut out = String::new();
        for (row, line) in self
            .buf
            .lines
            .iter()
            .enumerate()
            .take(to.0 + 1)
            .skip(from.0)
        {
            let a = if row == from.0 { from.1 } else { 0 };
            let b = if row == to.0 { to.1 } else { line.len() };
            out.extend(&line[a..b]);
            if row < to.0 {
                out.push('\n');
            }
        }
        Some(out)
    }

    /// Copy the selection, or the whole current line if nothing is selected.
    fn copy(&mut self) {
        let text = self.selected_text().unwrap_or_else(|| {
            let mut line: String = self.buf.lines[self.cur.0].iter().collect();
            line.push('\n');
            line
        });
        self.set_clipboard(text);
        self.message = "Copied".into();
    }

    pub(super) fn set_clipboard(&mut self, text: String) {
        // OSC 52 asks the terminal to put it on the system clipboard too.
        if !cfg!(test) {
            print!("\x1b]52;c;{}\x07", base64(text.as_bytes()));
            let _ = std::io::stdout().flush();
        }
        self.clipboard = text;
    }

    fn cut(&mut self) {
        self.copy();
        let (from, to) = self.selection().unwrap_or_else(|| {
            let row = self.cur.0;
            if row + 1 < self.buf.lines.len() {
                ((row, 0), (row + 1, 0))
            } else {
                ((row, 0), (row, self.buf.lines[row].len()))
            }
        });
        self.replace_selection(from, to, "");
        self.message = "Cut".into();
    }

    /// The rows touched by the selection (or the cursor's row).
    fn block(&self) -> (usize, usize) {
        match self.selection() {
            // A selection ending at the very start of a line leaves that line out.
            Some((from, to)) => (
                from.0,
                if to.1 == 0 && to.0 > from.0 {
                    to.0 - 1
                } else {
                    to.0
                },
            ),
            None => (self.cur.0, self.cur.0),
        }
    }

    /// Change every line of the block in one undo step.
    fn edit_block(&mut self, edit: impl Fn(&mut Line)) {
        let (first, last) = self.block();
        let mut new: Vec<Line> = self.buf.lines[first..=last].to_vec();
        new.iter_mut().for_each(edit);
        if new[..] == self.buf.lines[first..=last] {
            return;
        }
        let keep = self.anchor.is_some();
        self.buf
            .replace(first, last - first + 1, new, self.cur, (last, 0));
        if keep {
            // Keep whole lines selected so the key can be pressed again.
            self.anchor = Some((first, 0));
            self.set_cursor((last, usize::MAX));
        } else {
            self.set_cursor(self.cur);
        }
    }

    pub(super) fn shift_block(&mut self, right: bool) {
        if right {
            self.indent();
        } else {
            self.unindent();
        }
    }

    fn indent(&mut self) {
        let step = if is_makefile(&self.path) {
            vec!['\t']
        } else {
            vec![' '; tab()]
        };
        self.edit_block(|l| {
            if !l.is_empty() {
                l.splice(0..0, step.iter().copied());
            }
        });
    }

    fn unindent(&mut self) {
        self.edit_block(|l| {
            let n = if l.first() == Some(&'\t') {
                1
            } else {
                l.iter().take(tab()).take_while(|c| **c == ' ').count()
            };
            l.drain(..n);
        });
    }

    fn toggle_comment(&mut self) {
        if self.lang == Lang::Plain {
            return;
        }
        let mark: &[char] = match self.lang {
            Lang::Shell => &['#'],
            _ => &['/', '/'],
        };
        let start = |l: &Line| l.iter().position(|c| !c.is_whitespace());
        let commented = |l: &Line| start(l).map(|i| l[i..].starts_with(mark));
        let (first, last) = self.block();
        let all = self.buf.lines[first..=last]
            .iter()
            .filter_map(commented)
            .all(|c| c);
        self.edit_block(move |l| {
            let Some(i) = start(l) else { return };
            if all {
                let space = l.get(i + mark.len()) == Some(&' ');
                l.drain(i..i + mark.len() + space as usize);
            } else {
                l.splice(i..i, mark.iter().copied().chain([' ']));
            }
        });
    }

    /// Add a cursor on the line above or below, in the same column.
    pub(super) fn add_cursor(&mut self, delta: isize) {
        self.anchor = None;
        let x = match self.column {
            Some((_, x)) => x,
            None => screen_x(&self.buf.lines[self.cur.0], self.cur.1),
        };
        let first = self.column.map_or(self.cur.0, |c| c.0);
        let row = self
            .cur
            .0
            .saturating_add_signed(delta)
            .min(self.buf.lines.len() - 1);
        self.cur = (row, col_at(&self.buf.lines[row], x));
        self.want_x = x;
        self.column = Some((first, x));
        self.message = format!("{} cursors (Esc to finish)", first.abs_diff(row) + 1);
    }

    /// Put every cursor in screen column `x`.
    pub(super) fn set_column(&mut self, first: usize, x: usize) {
        self.cur.1 = col_at(&self.buf.lines[self.cur.0], x);
        self.want_x = x;
        self.column = Some((first, x));
    }

    /// Accept a suggestion at every cursor that has the same letters before it.
    pub(super) fn complete_column(&mut self, typed: &str, insert: &str) {
        let Some((start, x)) = self.column else {
            return;
        };
        let (first, last) = (start.min(self.cur.0), start.max(self.cur.0));
        let typed: Vec<char> = typed.chars().collect();
        let mut lines: Vec<Line> = self.buf.lines[first..=last].to_vec();
        let mut new_x = x;
        for (i, l) in lines.iter_mut().enumerate() {
            let col = col_at(l, x);
            if screen_x(l, col) == x && l[..col].ends_with(&typed) {
                let from = col - typed.len();
                l.splice(from..col, insert.chars());
                if first + i == self.cur.0 {
                    new_x = screen_x(l, from + insert.chars().count());
                }
            }
        }
        let cursor = (self.cur.0, col_at(&lines[self.cur.0 - first], new_x));
        self.buf
            .replace(first, last - first + 1, lines, self.cur, cursor);
        self.cur = cursor;
        self.set_column(start, new_x);
    }

    /// Keys while there are several cursors. Returns false to end that mode.
    pub(super) fn handle_column(&mut self, key: &Key) -> bool {
        let Some((start, x)) = self.column else {
            return false;
        };
        let (first, last) = (start.min(self.cur.0), start.max(self.cur.0));
        let mut lines: Vec<Line> = self.buf.lines[first..=last].to_vec();
        let mut new_x = x;
        // One line of text can be typed at every cursor at once.
        let text = match key {
            Key::Paste(s) => Some(s.clone()),
            Key::Ctrl('v') => Some(self.clipboard.clone()),
            Key::Tab if is_makefile(&self.path) => Some("\t".into()),
            Key::Tab => Some(" ".repeat(tab() - x % tab())),
            _ => None,
        }
        .filter(|t| !t.is_empty() && !t.contains(['\n', '\r']));
        match key {
            Key::Char(c) => {
                for l in &mut lines {
                    // Pad short lines so the text lines up.
                    while screen_x(l, l.len()) < x {
                        l.push(' ');
                    }
                    l.insert(col_at(l, x), *c);
                }
                new_x = x + width(*c, x);
            }
            Key::Paste(_) | Key::Ctrl('v') | Key::Tab if text.is_some() => {
                let text = text.unwrap_or_default();
                for l in &mut lines {
                    while screen_x(l, l.len()) < x {
                        l.push(' ');
                    }
                    let col = col_at(l, x);
                    l.splice(col..col, text.chars());
                }
                new_x = text.chars().fold(x, |at, c| at + width(c, at));
            }
            Key::Complete => {
                self.complete(true);
                return true;
            }
            Key::Backspace if x > 0 => {
                for l in &mut lines {
                    let col = col_at(l, x);
                    if col > 0 && screen_x(l, col) == x {
                        l.remove(col - 1);
                    }
                }
                new_x = x - 1;
            }
            Key::Delete => {
                for l in &mut lines {
                    let col = col_at(l, x);
                    if col < l.len() {
                        l.remove(col);
                    }
                }
            }
            Key::Backspace => {}
            Key::Left => new_x = x.saturating_sub(1),
            Key::Right => new_x = x + 1,
            Key::Esc => {
                self.column = None;
                self.message.clear();
                return true;
            }
            _ => return false,
        }
        let row = self.cur.0;
        let cursor = (row, col_at(&lines[row - first], new_x));
        if lines[..] != self.buf.lines[first..=last] {
            self.buf
                .replace(first, last - first + 1, lines, self.cur, cursor);
        }
        self.cur = cursor;
        self.want_x = new_x;
        self.column = Some((start, new_x));
        true
    }

    /// Selection keys. Returns true if the key is fully dealt with.
    pub(super) fn handle_selection(&mut self, key: &Key) -> bool {
        match key {
            Key::AltUp => self.add_cursor(-1),
            Key::AltDown => self.add_cursor(1),
            Key::Ctrl('s') => return false, // saving keeps the cursors
            _ if self.handle_column(key) => {
                if matches!(key, Key::Char(_)) {
                    self.complete(false);
                }
            }
            Key::Shift(moved) => {
                self.column = None;
                let anchor = self.anchor.unwrap_or(self.cur);
                self.move_cursor(moved);
                self.anchor = Some(anchor);
            }
            _ => {
                self.column = None;
                return self.handle_block_key(key);
            }
        }
        true
    }

    fn handle_block_key(&mut self, key: &Key) -> bool {
        let selection = self.selection();
        match key {
            Key::Ctrl('a') => {
                let last = self.buf.lines.len() - 1;
                self.anchor = Some((0, 0));
                self.set_cursor((last, usize::MAX));
            }
            Key::Ctrl('c') => self.copy(),
            Key::Ctrl('x') => self.cut(),
            Key::Ctrl('v') => {
                let text = self.clipboard.clone();
                let (from, to) = selection.unwrap_or((self.cur, self.cur));
                self.replace_selection(from, to, &text);
            }
            Key::Comment => self.toggle_comment(),
            Key::BackTab => self.unindent(),
            Key::Tab if selection.is_some_and(|(a, b)| a.0 != b.0) => self.indent(),
            Key::Char(c) if self.surround(*c) => {}
            Key::Char(c) if selection.is_some() => {
                let (from, to) = selection.unwrap();
                self.replace_selection(from, to, &c.to_string());
            }
            Key::Paste(s) if selection.is_some() => {
                let (from, to) = selection.unwrap();
                self.replace_selection(from, to, s);
            }
            Key::Backspace | Key::Delete if selection.is_some() => {
                let (from, to) = selection.unwrap();
                self.replace_selection(from, to, "");
            }
            Key::Enter | Key::Tab if selection.is_some() => {
                let (from, to) = selection.unwrap();
                self.replace_selection(from, to, "");
                return false; // then do the normal thing
            }
            Key::Esc => self.anchor = None,
            _ => {
                self.anchor = None;
                return false;
            }
        }
        true
    }

    pub(super) fn handle_mouse(&mut self, m: Mouse) {
        if self.prompting() {
            return;
        }
        let (side, gutter, height) = self.layout;
        let over_tree = m.x < side;
        match m.button {
            // Wheel: scroll without moving the cursor.
            64 | 65 => {
                let by: isize = if m.button == 64 { -3 } else { 3 };
                if over_tree {
                    let max = self.tree.rows.len().saturating_sub(1);
                    self.tree.top = self.tree.top.saturating_add_signed(by).min(max);
                    self.tree.selected = self
                        .tree
                        .selected
                        .clamp(self.tree.top, (self.tree.top + height - 1).min(max));
                } else {
                    self.menu = None;
                    self.top = self
                        .top
                        .saturating_add_signed(by)
                        .min(self.buf.lines.len() - 1);
                    self.follow = false;
                }
            }
            // Left button: press (0) or drag (32).
            0 | 32 if m.down => {
                self.follow = true;
                let press = m.button == 0;
                if press && over_tree {
                    let i = self.tree.top + m.y;
                    if m.y < height && i < self.tree.rows.len() {
                        self.tree.selected = i;
                        self.in_tree = true;
                        self.menu = None; // or Enter would accept a suggestion
                        self.handle(Key::Enter);
                    }
                    return;
                }
                if over_tree || !self.has_file() || (press && m.y >= height) {
                    return;
                }
                self.menu = None;
                self.column = None;
                self.in_tree = false;
                let row = (self.top + m.y.min(height)).min(self.buf.lines.len() - 1);
                let target = (m.x.saturating_sub(side + gutter)) + self.left;
                let pos = (row, col_at(&self.buf.lines[row], target));
                if press {
                    if matches!(self.vi.mode, vi::Mode::Visual | vi::Mode::Lines) {
                        self.vi_reset();
                    }
                    self.anchor = Some(pos);
                }
                self.set_cursor(pos);
                // Clicking a line number selects that line.
                if press && m.x < side + gutter {
                    self.anchor = Some((row, 0));
                    let end = if row + 1 < self.buf.lines.len() {
                        (row + 1, 0)
                    } else {
                        (row, usize::MAX)
                    };
                    self.set_cursor(end);
                }
            }
            _ => {}
        }
    }

    pub(super) fn update_layout(&mut self) -> (usize, usize, usize, usize) {
        let (rows, cols) = terminal::size();
        let height = rows.saturating_sub(2).max(1);
        let gutter = self.buf.lines.len().to_string().len() + 1;
        // Width of the file panel, including its divider.
        let side = if self.show_tree {
            (cols / 3).min(32)
        } else {
            0
        };
        self.layout = (side, gutter, height);
        (rows, cols, side, gutter)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor(text: &str) -> Editor {
        let mut e = Editor::blank(std::env::temp_dir(), false);
        e.buf = crate::text::buffer::Buffer::from_text(text);
        e.path = "t.rs".into();
        e.lang = Lang::Rust;
        e
    }

    #[test]
    fn block_edits_are_one_undo_step() {
        let mut e = editor("a\n  b\nc");
        e.handle(Key::Shift(Box::new(Key::Down)));
        e.handle(Key::Shift(Box::new(Key::Down)));
        e.handle(Key::Shift(Box::new(Key::End)));
        e.handle(Key::Tab);
        assert_eq!(e.buf.text(), "    a\n      b\n    c");
        e.handle(Key::Comment);
        assert_eq!(e.buf.text(), "    // a\n      // b\n    // c");
        e.handle(Key::Comment);
        e.handle(Key::BackTab);
        assert_eq!(e.buf.text(), "a\n  b\nc");
        e.handle(Key::Char('z'));
        assert_eq!(e.buf.text(), "z");
        e.handle(Key::Ctrl('z'));
        assert_eq!(e.buf.text(), "a\n  b\nc");
    }

    #[test]
    fn makefiles_indent_with_tabs() {
        let mut e = editor("a\nb");
        e.path = "Makefile".into();
        e.handle(Key::Ctrl('a'));
        e.handle(Key::Tab);
        assert_eq!(e.buf.text(), "\ta\n\tb");
    }

    #[test]
    fn several_cursors() {
        let mut e = editor("one\n\nsix");
        e.handle(Key::End);
        e.handle(Key::AltDown);
        e.handle(Key::AltDown);
        e.handle(Key::Char(';'));
        assert_eq!(e.buf.text(), "one;\n   ;\nsix;");
        e.handle(Key::Backspace);
        assert_eq!(e.buf.text(), "one\n   \nsix");
    }

    #[test]
    fn mouse_drag_selects() {
        let mut e = editor("hello\nworld");
        e.layout = (0, 2, 10);
        e.handle(Key::Mouse(Mouse {
            button: 0,
            x: 4,
            y: 0,
            down: true,
        }));
        e.handle(Key::Mouse(Mouse {
            button: 32,
            x: 4,
            y: 1,
            down: true,
        }));
        assert_eq!(e.selected_text().as_deref(), Some("llo\nwo"));
        assert_eq!(base64(b"Ma"), "TWE=");
    }
}
