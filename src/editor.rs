//! Cursor movement, commands and drawing.

use std::fmt::Write as _;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;

use crate::buffer::{Buffer, Pos};
use crate::complete::{self, is_word, Menu};
use crate::lsp::Servers;
use crate::input::{Key, Parser};
use crate::syntax::{self, Kind, Lang, State};
use crate::tree::Tree;
use crate::update::{self, Release};
use crate::{build, home, term};

mod files;
mod select;

const TAB: usize = 4;
const LINE_BG: &str = "\x1b[48;5;236m";
const SELECT_BG: &str = "\x1b[48;5;24m";

/// An open file that is not on screen right now.
struct Parked {
    buf: Buffer,
    path: PathBuf,
    cur: Pos,
    top: usize,
    left: usize,
}

/// A path as shown on screen: starting at the main folder when it is inside it.
fn short<'a>(path: &'a Path, home: &Path) -> &'a Path {
    home.parent().and_then(|p| path.strip_prefix(p).ok()).unwrap_or(path)
}

struct Naming {
    dir: PathBuf,
    folder: bool,
    name: String,
}

impl Naming {
    fn prompt(&self, home: &Path) -> String {
        let kind = if self.folder { "folder" } else { "file" };
        let dir = short(&self.dir, home);
        format!("New {kind} in {}{}: {}", dir.display(), std::path::MAIN_SEPARATOR, self.name)
    }
}

pub struct Editor {
    buf: Buffer,
    path: PathBuf, // empty when no file is open
    others: Vec<Parked>,
    tree: Tree,
    show_tree: bool,
    in_tree: bool, // keys go to the file panel
    servers: Servers,
    menu: Option<Menu>,
    updates: Receiver<Release>,
    update: Option<Release>, // a newer version that can be installed
    naming: Option<Naming>, // Some while asking for a new file or folder name
    opening: Option<String>, // Some while asking which folder to open
    asking: Option<files::Ask>, // Some while asking about a move or delete
    home: PathBuf,           // the main folder; the file panel stays inside it
    lang: Lang,
    cur: Pos,
    want_x: usize, // screen column to return to when moving up and down
    top: usize,
    left: usize,
    message: String,
    search: Option<String>, // Some while the search prompt is open
    last_search: String,
    quit_armed: bool,
    pub done: bool,
    anchor: Option<Pos>,            // where the selection started
    column: Option<(usize, usize)>, // several cursors: first row and screen column
    clipboard: String,
    follow: bool, // scroll to keep the cursor visible
    layout: (usize, usize, usize), // file panel width, line number width, text rows
}

/// How many screen columns a character takes when it starts at column `x`.
fn width(c: char, x: usize) -> usize {
    match c {
        '\t' => TAB - x % TAB,
        // Japanese, Chinese, Korean and full-width forms use two columns.
        '\u{1100}'..='\u{115F}' | '\u{2E80}'..='\u{A4CF}' | '\u{AC00}'..='\u{D7A3}' | '\u{F900}'..='\u{FAFF}'
        | '\u{FE30}'..='\u{FE4F}' | '\u{FF00}'..='\u{FF60}' | '\u{FFE0}'..='\u{FFE6}' | '\u{20000}'..='\u{3FFFD}' => 2,
        _ => 1,
    }
}

fn screen_x(line: &[char], col: usize) -> usize {
    line[..col].iter().fold(0, |x, &c| x + width(c, x))
}

fn col_at(line: &[char], target: usize) -> usize {
    let mut x = 0;
    for (i, &c) in line.iter().enumerate() {
        x += width(c, x);
        if x > target {
            return i;
        }
    }
    line.len()
}

impl Editor {
    pub fn start(path: Option<PathBuf>) -> io::Result<Self> {
        let home = home::dir()?;
        let mut path = path.unwrap_or_else(|| home.clone());
        // A new file given by name alone belongs in the main folder.
        if !path.exists() && path.parent().is_some_and(|p| p.as_os_str().is_empty()) {
            path = home.join(path);
        }
        let folder = path.is_dir();
        let (mut root, mut note) = (home.clone(), String::new());
        if folder {
            (root, note) = home::import(&path, &home)?;
        }
        let mut ed = Editor::blank(root, folder);
        ed.home = home;
        ed.updates = update::check_in_background();
        if !folder {
            ed.buf = Buffer::open(&path)?;
            ed.lang = syntax::detect(&path.to_string_lossy());
            ed.path = path;
            ed.sync_server();
        }
        ed.message = if note.is_empty() {
            "^E files  ^S save  ^Q quit  ^F find  ^Z undo  F5 build  F6 run".into()
        } else {
            note
        };
        Ok(ed)
    }

    /// An editor with no file, rooted at `root`. Does not touch the network.
    fn blank(root: PathBuf, show_tree: bool) -> Self {
        Editor {
            buf: Buffer::from_text(""),
            path: PathBuf::new(),
            lang: Lang::Plain,
            others: Vec::new(),
            home: root.clone(),
            tree: Tree::new(root),
            show_tree,
            in_tree: show_tree,
            servers: Servers::default(),
            menu: None,
            updates: std::sync::mpsc::channel().1,
            update: None,
            naming: None,
            opening: None,
            asking: None,
            cur: (0, 0),
            want_x: 0,
            top: 0,
            left: 0,
            message: String::new(),
            search: None,
            last_search: String::new(),
            quit_armed: false,
            done: false,
            anchor: None,
            column: None,
            clipboard: String::new(),
            follow: true,
            layout: (0, 2, 22),
        }
    }

    /// Show another file, keeping the current one (and its unsaved edits) in memory.
    fn switch_to(&mut self, path: &Path) -> bool {
        if same_file(path, &self.path) {
            return true;
        }
        let next = match self.others.iter().position(|o| same_file(path, &o.path)) {
            Some(i) => self.others.remove(i),
            None => match Buffer::open(path) {
                Ok(buf) => Parked { buf, path: path.to_path_buf(), cur: (0, 0), top: 0, left: 0 },
                Err(e) => {
                    self.message = if e.kind() == io::ErrorKind::InvalidData {
                        "Not a text file".into()
                    } else {
                        format!("Could not open: {e}")
                    };
                    return false;
                }
            },
        };
        let old = Parked {
            buf: std::mem::replace(&mut self.buf, next.buf),
            path: std::mem::replace(&mut self.path, next.path),
            cur: self.cur,
            top: self.top,
            left: self.left,
        };
        if !old.path.as_os_str().is_empty() {
            self.others.push(old);
        }
        self.lang = syntax::detect(&self.path.to_string_lossy());
        self.anchor = None;
        self.column = None;
        self.follow = true;
        self.top = next.top;
        self.left = next.left;
        self.set_cursor(next.cur);
        self.sync_server();
        true
    }

    fn install_update(&mut self) {
        self.message = "Updating...".into();
        let _ = self.draw();
        let found = match self.update.take() {
            Some(r) => Ok(Some(r)),
            None => update::check(),
        };
        self.message = match found {
            Ok(Some(r)) => match update::install(&r) {
                Ok(()) => format!("Updated to {}. Restart Rustease to use it.", r.version),
                Err(e) => format!("Update failed: {e}"),
            },
            Ok(None) => format!("Already up to date ({})", update::VERSION),
            Err(e) => format!("Update check failed: {e}"),
        };
    }

    /// Tell the language server about this file, so it can start reading the project.
    fn sync_server(&mut self) {
        if self.lang != Lang::Plain {
            self.servers.sync(self.lang, &self.path, self.buf.text());
        }
    }

    /// The part of the word to the left of the cursor, from column `start`.
    fn typed(&self, start: usize) -> String {
        self.buf.lines[self.cur.0][start..self.cur.1].iter().collect()
    }

    fn open_menu(&mut self) {
        let (row, col) = self.cur;
        let line = &self.buf.lines[row];
        let start = col - line[..col].iter().rev().take_while(|&&c| is_word(c)).count();
        let utf16 = line[..col].iter().map(|c| c.len_utf16()).sum();
        let typed = self.typed(start);
        // Other files may have unsaved changes the server should know about.
        for o in self.others.iter().filter(|o| syntax::detect(&o.path.to_string_lossy()) == self.lang) {
            if o.buf.dirty() {
                self.servers.sync(self.lang, &o.path, o.buf.text());
            }
        }
        self.sync_server();
        let answer = self.servers.complete(self.lang, &self.path, row, utf16);
        let (mut menu, note) = match answer {
            Ok(items) => (Menu::new(items, start, &typed), String::new()),
            Err(note) => (Menu::new(Vec::new(), start, &typed), note),
        };
        let mut source = "from the language server".to_string();
        if menu.shown.is_empty() {
            let files = std::iter::once(&self.buf).chain(self.others.iter().map(|o| &o.buf));
            menu = Menu::new(complete::words(files.map(|b| b.lines.as_slice()), self.lang), start, &typed);
            source = if note.is_empty() { "words from open files".into() } else { format!("{note}; showing words") };
        }
        if menu.shown.is_empty() {
            self.message = if note.is_empty() { "No completions".into() } else { note };
        } else {
            self.message = format!("Enter/Tab accept, Esc close ({source})");
            self.menu = Some(menu);
        }
    }

    /// Keys while the menu is open. Returns false if the key still needs handling.
    fn handle_menu(&mut self, key: &Key) -> bool {
        let Some(mut menu) = self.menu.take() else { return false };
        match key {
            Key::Up => menu.step(-1),
            Key::Down | Key::Complete => menu.step(1),
            Key::Esc => return true,
            Key::Enter | Key::Tab => {
                let (row, col) = self.cur;
                let line = &self.buf.lines[row];
                let mut text: String = line[..menu.start].iter().collect();
                text.push_str(&menu.item(menu.selected).insert);
                let mut new: Vec<Vec<char>> = text.split('\n').map(|l| l.trim_end_matches('\r').chars().collect()).collect();
                let end = (row + new.len() - 1, new[new.len() - 1].len());
                new.last_mut().unwrap().extend_from_slice(&line[col..]);
                self.buf.replace(row, 1, new, self.cur, end);
                self.set_cursor(end);
                return true;
            }
            Key::Char(c) if is_word(*c) => {
                let p = self.buf.insert(self.cur, &c.to_string());
                self.set_cursor(p);
                menu.filter(&self.typed(menu.start));
                self.menu = Some(menu).filter(|m| !m.shown.is_empty());
                return true;
            }
            Key::Backspace if self.cur.1 > menu.start => {
                let (row, col) = self.cur;
                self.buf.delete((row, col - 1), self.cur, self.cur);
                self.set_cursor((row, col - 1));
                menu.filter(&self.typed(menu.start));
                self.menu = Some(menu);
                return true;
            }
            _ => return false,
        }
        self.menu = Some(menu);
        true
    }

    fn draw_menu(&self, out: &mut String, row: usize, col: usize, height: usize, cols: usize) {
        let Some(menu) = &self.menu else { return };
        let count = menu.shown.len().min(8).min(height);
        let first = (menu.selected + 1).saturating_sub(count);
        let labels: Vec<&str> = (first..first + count).map(|i| menu.item(i).label.as_str()).collect();
        let w = labels.iter().map(|l| l.chars().count()).max().unwrap_or(0).clamp(10, 40).min(cols.saturating_sub(2));
        // Below the cursor if it fits, otherwise above.
        let y = if row + count < height { row + 1 } else { row.saturating_sub(count) };
        let x = col.min(cols.saturating_sub(w + 2));
        for (i, label) in labels.iter().enumerate() {
            let text: String = label.chars().filter(|c| !c.is_control()).take(w).collect();
            let style = if first + i == menu.selected { "\x1b[30;46m" } else { "\x1b[37;100m" };
            let _ = write!(out, "\x1b[{};{}H{style} {text:<w$} \x1b[0m", y + i + 1, x + 1);
        }
    }

    fn unsaved(&self) -> usize {
        self.others.iter().filter(|o| o.buf.dirty()).count() + self.buf.dirty() as usize
    }

    /// Save every changed file (used before building).
    fn save_all(&mut self) -> bool {
        for o in self.others.iter_mut().filter(|o| o.buf.dirty()) {
            if let Err(e) = o.buf.save(&o.path) {
                self.message = format!("Could not save {}: {e}", o.path.display());
                return false;
            }
        }
        !self.buf.dirty() || self.save()
    }

    fn toggle_tree(&mut self) {
        if self.in_tree && !self.path.as_os_str().is_empty() {
            self.show_tree = false;
            self.in_tree = false;
        } else {
            self.tree.refresh();
            self.show_tree = true;
            self.in_tree = true;
            self.message = "n file  m folder  r move/rename  d delete  o open folder  h main folder".into();
        }
    }

    fn handle_naming(&mut self, key: Key) {
        let Some(mut n) = self.naming.take() else { return };
        match key {
            Key::Esc => return,
            Key::Enter => {
                match self.tree.create(&n.dir, n.name.trim(), n.folder) {
                    Ok(path) if !n.folder => {
                        if self.switch_to(&path) {
                            self.in_tree = false;
                            self.message = format!("Created {}", short(&path, &self.home).display());
                        }
                    }
                    Ok(path) => self.message = format!("Created {}", short(&path, &self.home).display()),
                    Err(e) => self.message = format!("Could not create: {e}"),
                }
                return;
            }
            Key::Backspace => {
                n.name.pop();
            }
            Key::Char(c) => n.name.push(c),
            Key::Paste(s) => n.name.extend(s.chars().filter(|c| !c.is_control())),
            _ => {}
        }
        self.naming = Some(n);
    }

    fn open_folder(&mut self, typed: &str) {
        // Windows "Copy as path" puts quotes around the path.
        let typed = typed.trim().trim_matches('"');
        if typed.is_empty() {
            return;
        }
        // A short name means a folder in the main folder, if there is one.
        let inside = self.home.join(typed);
        let source = if inside.is_dir() { inside } else { PathBuf::from(typed) };
        match home::import(&source, &self.home) {
            Ok((folder, note)) => {
                self.tree = Tree::new(folder);
                self.message = note;
            }
            Err(e) => self.message = format!("Could not open folder: {e}"),
        }
    }

    fn handle_opening(&mut self, key: Key) {
        let Some(mut typed) = self.opening.take() else { return };
        match key {
            Key::Esc => return,
            Key::Enter => return self.open_folder(&typed),
            Key::Backspace => {
                typed.pop();
            }
            Key::Char(c) => typed.push(c),
            Key::Paste(s) => typed.extend(s.chars().filter(|c| !c.is_control())),
            _ => {}
        }
        self.opening = Some(typed);
    }

    fn handle_tree(&mut self, key: Key) {
        let page = term::size().0 as isize - 2;
        match key {
            Key::Up => self.tree.step(-1),
            Key::Down => self.tree.step(1),
            Key::PageUp => self.tree.step(-page),
            Key::PageDown => self.tree.step(page),
            Key::Home => self.tree.selected = 0,
            Key::End => self.tree.step(isize::MAX),
            Key::Left => self.tree.collapse(),
            Key::Backspace if self.tree.root != self.home => self.tree.go_up(),
            Key::Char('o') => self.opening = Some(String::new()),
            Key::Char('r') => self.ask_move(),
            Key::Char('d') | Key::Delete => self.ask_delete(),
            Key::Char('h') => self.tree = Tree::new(self.home.clone()),
            Key::Char(c @ ('n' | 'm')) => {
                self.naming = Some(Naming { dir: self.tree.target_dir(), folder: c == 'm', name: String::new() });
            }
            Key::Enter | Key::Right => {
                if let Some(path) = self.tree.activate() {
                    if self.switch_to(&path) {
                        self.in_tree = false;
                        self.message.clear();
                    }
                }
            }
            Key::Esc if !self.path.as_os_str().is_empty() => self.in_tree = false,
            _ => {}
        }
    }

    pub fn run(&mut self) -> io::Result<()> {
        let mut raw = term::RawMode::new()?;
        let mut parser = Parser::default();
        while !self.done {
            self.draw()?;
            if !self.wait_for_input()? {
                continue; // something on screen changed: draw it
            }
            for key in parser.feed(&term::read_input()?) {
                match key {
                    Key::Ctrl('o') if self.search.is_none() && self.naming.is_none() && self.opening.is_none() && self.asking.is_none() => {
                        drop(raw); // the normal screen still holds the last output
                        println!("\nPress Enter to return to the editor.");
                        io::stdin().read_line(&mut String::new())?;
                        raw = term::RawMode::new()?;
                        self.draw()?;
                    }
                    Key::F5 | Key::Ctrl('b') | Key::F6 | Key::Ctrl('r') if self.search.is_none() && self.naming.is_none() && self.opening.is_none() && self.asking.is_none() => {
                        let run = matches!(key, Key::F6 | Key::Ctrl('r'));
                        drop(raw); // give the normal screen to the compiler
                        self.build(run);
                        io::stdin().read_line(&mut String::new())?; // "press Enter"
                        raw = term::RawMode::new()?;
                        self.draw()?;
                    }
                    _ => self.handle(key),
                }
                if self.done {
                    break;
                }
            }
        }
        Ok(())
    }

    /// Wait for a key, giving up when the screen needs redrawing anyway.
    fn wait_for_input(&mut self) -> io::Result<bool> {
        let seen = (term::clock(), term::size());
        loop {
            if term::wait_input(500)? {
                return Ok(true);
            }
            if let Ok(release) = self.updates.try_recv() {
                self.message = format!("Version {} is available. Press Ctrl+U to install it.", release.version);
                self.update = Some(release);
                return Ok(false);
            }
            if (term::clock(), term::size()) != seen {
                return Ok(false);
            }
        }
    }

    fn line_len(&self, row: usize) -> usize {
        self.buf.lines[row].len()
    }

    fn set_cursor(&mut self, pos: Pos) {
        let row = pos.0.min(self.buf.lines.len() - 1);
        self.cur = (row, pos.1.min(self.line_len(row)));
        self.want_x = screen_x(&self.buf.lines[row], self.cur.1);
    }

    fn vertical(&mut self, delta: isize) {
        let row = self.cur.0.saturating_add_signed(delta).min(self.buf.lines.len() - 1);
        self.cur = (row, col_at(&self.buf.lines[row], self.want_x));
    }

    fn save(&mut self) -> bool {
        match self.buf.save(&self.path) {
            Ok(()) => {
                self.message = format!("Saved {}", self.path.display());
                true
            }
            Err(e) => {
                self.message = format!("Could not save: {e}");
                false
            }
        }
    }

    fn move_cursor(&mut self, key: &Key) {
        let (row, col) = self.cur;
        match key {
            Key::Left if col > 0 => self.set_cursor((row, col - 1)),
            Key::Left if row > 0 => self.set_cursor((row - 1, usize::MAX)),
            Key::Right if col < self.line_len(row) => self.set_cursor((row, col + 1)),
            Key::Right if row + 1 < self.buf.lines.len() => self.set_cursor((row + 1, 0)),
            Key::Up => self.vertical(-1),
            Key::Down => self.vertical(1),
            Key::PageUp => self.vertical(-(term::size().0 as isize - 2)),
            Key::PageDown => self.vertical(term::size().0 as isize - 2),
            Key::Home => self.set_cursor((row, 0)),
            Key::End => self.set_cursor((row, usize::MAX)),
            _ => {}
        }
    }

    fn handle(&mut self, key: Key) {
        if let Key::Mouse(m) = key {
            return self.handle_mouse(m);
        }
        self.follow = true;
        if self.asking.is_some() {
            return self.handle_asking(key);
        }
        if self.opening.is_some() {
            return self.handle_opening(key);
        }
        if self.naming.is_some() {
            return self.handle_naming(key);
        }
        if self.search.is_some() {
            return self.handle_search(key);
        }
        if self.handle_menu(&key) {
            return;
        }
        if key != Key::Ctrl('q') {
            self.quit_armed = false;
        }
        if key == Key::Ctrl('u') {
            return self.install_update();
        }
        if matches!(key, Key::F2 | Key::Ctrl('e')) {
            return self.toggle_tree();
        }
        if key != Key::Ctrl('q') {
            if self.in_tree {
                return self.handle_tree(key);
            }
            if self.path.as_os_str().is_empty() {
                return;
            }
        }
        if key != Key::Ctrl('q') && self.handle_selection(&key) {
            return;
        }
        let (row, col) = self.cur;
        match key {
            Key::Ctrl('q') => {
                if self.unsaved() > 0 && !self.quit_armed {
                    self.quit_armed = true;
                    self.message = format!("{} unsaved file(s)! ^Q again to discard, or save with ^S.", self.unsaved());
                } else {
                    self.done = true;
                }
            }
            Key::Ctrl('s') => {
                self.save();
            }
            Key::Ctrl('z') => {
                if let Some(p) = self.buf.undo() {
                    self.set_cursor(p);
                }
            }
            Key::Ctrl('y') => {
                if let Some(p) = self.buf.redo() {
                    self.set_cursor(p);
                }
            }
            Key::Ctrl('f') => self.search = Some(String::new()),
            Key::Ctrl('g') => self.find(true),
            Key::Complete => self.open_menu(),
            Key::Char(c) => {
                let p = self.buf.insert(self.cur, &c.to_string());
                self.set_cursor(p);
            }
            Key::Paste(s) => {
                let p = self.buf.insert(self.cur, &s);
                self.set_cursor(p);
            }
            Key::Tab => {
                let is_makefile = self.path.file_name().is_some_and(|n| n.eq_ignore_ascii_case("makefile"));
                let text = if is_makefile {
                    "\t".to_string()
                } else {
                    " ".repeat(TAB - screen_x(&self.buf.lines[row], col) % TAB)
                };
                let p = self.buf.insert(self.cur, &text);
                self.set_cursor(p);
            }
            Key::Enter => {
                let line = &self.buf.lines[row];
                let mut indent: String = line[..col].iter().take_while(|c| **c == ' ' || **c == '\t').collect();
                let opens = line[..col].iter().rev().find(|c| !c.is_whitespace()) == Some(&'{');
                let closes = line.get(col) == Some(&'}');
                let outer = indent.clone();
                if opens {
                    indent.push_str(&" ".repeat(TAB));
                }
                let p = if opens && closes {
                    self.buf.insert(self.cur, &format!("\n{indent}\n{outer}"));
                    (row + 1, indent.chars().count())
                } else {
                    self.buf.insert(self.cur, &format!("\n{indent}"))
                };
                self.set_cursor(p);
            }
            Key::Backspace => {
                if col > 0 {
                    self.buf.delete((row, col - 1), self.cur, self.cur);
                    self.set_cursor((row, col - 1));
                } else if row > 0 {
                    let to = (row - 1, self.line_len(row - 1));
                    self.buf.delete(to, self.cur, self.cur);
                    self.set_cursor(to);
                }
            }
            Key::Delete => {
                if col < self.line_len(row) {
                    self.buf.delete(self.cur, (row, col + 1), self.cur);
                } else if row + 1 < self.buf.lines.len() {
                    self.buf.delete(self.cur, (row + 1, 0), self.cur);
                }
            }
            Key::Left | Key::Right | Key::Up | Key::Down | Key::PageUp | Key::PageDown | Key::Home | Key::End => {
                self.move_cursor(&key)
            }
            _ => {}
        }
    }

    fn handle_search(&mut self, key: Key) {
        let Some(mut q) = self.search.take() else { return };
        match key {
            Key::Esc => return,
            Key::Enter => {
                self.last_search = q;
                return self.find(false);
            }
            Key::Backspace => {
                q.pop();
            }
            Key::Char(c) => q.push(c),
            Key::Paste(s) => q.extend(s.chars().filter(|c| !c.is_control())),
            _ => {}
        }
        self.search = Some(q);
    }

    /// Search forward, wrapping around. `skip` ignores a match at the cursor.
    fn find(&mut self, skip: bool) {
        let q: Vec<char> = self.last_search.chars().collect();
        if q.is_empty() {
            return;
        }
        let total = self.buf.lines.len();
        for step in 0..=total {
            let row = (self.cur.0 + step) % total;
            let from = if step == 0 { self.cur.1 + skip as usize } else { 0 };
            let line = &self.buf.lines[row];
            if let Some(col) = (from..line.len()).find(|&c| line[c..].starts_with(&q)) {
                self.set_cursor((row, col));
                self.message = "^G finds the next match".into();
                return;
            }
        }
        self.message = format!("Not found: {}", self.last_search);
    }

    fn build(&mut self, run: bool) {
        self.menu = None;
        if !self.save_all() {
            println!("{}\nPress Enter to return.", self.message);
            return;
        }
        let Some(mut job) = build::job(self.lang, &self.path, run) else {
            println!("Only .rs and .c files can be built.\nPress Enter to return.");
            return;
        };
        let cargo = job.command.get_program() == "cargo";
        println!("\n----- building -----");
        // Compiler messages go to stderr; capture them, leave stdout/stdin attached.
        let result = job
            .command
            .current_dir(&job.dir)
            .stderr(std::process::Stdio::piped())
            .stdout(std::process::Stdio::inherit())
            .stdin(std::process::Stdio::inherit())
            .spawn()
            .and_then(|mut child| {
                // Echo stderr as it arrives so prompts and progress stay visible.
                let mut all = Vec::new();
                if let Some(mut err) = child.stderr.take() {
                    let mut chunk = [0u8; 4096];
                    loop {
                        let n = io::Read::read(&mut err, &mut chunk)?;
                        if n == 0 {
                            break;
                        }
                        io::stderr().write_all(&chunk[..n])?;
                        all.extend_from_slice(&chunk[..n]);
                    }
                }
                Ok((child.wait()?, String::from_utf8_lossy(&all).into_owned()))
            });
        match result {
            Ok((status, errors)) => {
                let error = build::first_error(&errors, &job.dir);
                // The exe path below must be worked out from the file that was built.
                let built = self.path.clone();
                if let Some((file, row, col)) = error {
                    if self.switch_to(&file) {
                        self.set_cursor((row, col));
                        self.in_tree = false;
                        self.message = "Jumped to the first error".into();
                    }
                } else {
                    self.message = if status.success() { "Finished OK".into() } else { format!("Failed: {status}") };
                }
                if run && !cargo && status.success() {
                    println!("----- program output -----");
                    let _ = io::stdout().flush();
                    let exe = build::output_of(&std::path::absolute(&built).unwrap_or_default());
                    match std::process::Command::new(exe).current_dir(&job.dir).status() {
                        Ok(s) => self.message = format!("Program ended: {s}"),
                        Err(e) => self.message = format!("Could not run: {e}"),
                    }
                }
            }
            Err(e) => self.message = format!("Could not start the compiler: {e}"),
        }
        if !run && self.message == "Finished OK" {
            self.message = "Built OK. F5 only builds: press F6 (or Ctrl+R) to run it.".into();
        }
        println!("\n----- {} -----\nPress Enter to return. Ctrl+O in the editor shows this again.", self.message);
    }

    fn draw_tree_row(&self, out: &mut String, i: usize, w: usize) {
        let mut text = String::new();
        let mut x = 0;
        if let Some(e) = self.tree.rows.get(i) {
            let mark = match (e.is_dir, self.tree.is_open(&e.path)) {
                (false, _) => "  ",
                (true, false) => "+ ",
                (true, true) => "- ",
            };
            let label = format!("{}{mark}{}", "  ".repeat(e.depth), e.name);
            for c in label.chars().map(|c| if c.is_control() { '?' } else { c }) {
                if x + width(c, x) > w {
                    break;
                }
                x += width(c, x);
                text.push(c);
            }
        }
        let style = if i == self.tree.selected && self.in_tree {
            "\x1b[7m"
        } else if i == self.tree.selected {
            "\x1b[1m"
        } else {
            ""
        };
        let _ = write!(out, "{style}{text}{:pad$}\x1b[0m\x1b[90m│\x1b[0m", "", pad = w - x);
    }

    fn draw_line(&self, out: &mut String, row: usize, line: &[char], state: State, gutter: usize, text_w: usize) -> State {
        let current = row == self.cur.0 && !self.in_tree;
        let selection = self.selection();
        let selected = |col: usize| selection.is_some_and(|(a, b)| (row, col) >= a && (row, col) < b);
        // Screen column of an extra cursor on this row.
        let extra = self
            .column
            .filter(|&(first, _)| row != self.cur.0 && row >= first.min(self.cur.0) && row <= first.max(self.cur.0))
            .map(|c| c.1);
        let base = if current && selection.is_none() { LINE_BG } else { "" };
        let number = if current { "\x1b[1;37m" } else { "\x1b[90m" };
        let _ = write!(out, "{base}{number}{:>w$} \x1b[0m{base}", row + 1, w = gutter - 1);

        let (kinds, next) = syntax::highlight(self.lang, line, state);
        let (mut x, mut last) = (0, (Kind::Normal, base));
        let end = self.left + text_w;
        for (col, (&c, &k)) in line.iter().zip(&kinds).enumerate() {
            let w = width(c, x);
            if x >= end {
                break;
            }
            if x + w > self.left {
                let bg = if extra.is_some_and(|e| e >= x && e < x + w) {
                    "\x1b[7m"
                } else if selected(col) {
                    SELECT_BG
                } else {
                    base
                };
                if (k, bg) != last {
                    out.push_str(color(k));
                    out.push_str(bg);
                    last = (k, bg);
                }
                if c == '\t' || x < self.left || x + w > end {
                    let visible = (x + w).min(end) - x.max(self.left);
                    out.extend(std::iter::repeat_n(' ', visible));
                } else {
                    // Never send control characters from a file to the terminal.
                    out.push(if c.is_control() { '?' } else { c });
                }
            }
            x += w;
        }
        // After the text: extra cursors, a selected line break, the line highlight.
        out.push_str("\x1b[0m");
        let mut at = x.max(self.left);
        while at < end {
            let bg = if extra == Some(at) {
                "\x1b[7m"
            } else if at == x && selected(line.len()) {
                SELECT_BG
            } else {
                base
            };
            if bg.is_empty() && extra.is_none_or(|e| e < at) {
                break;
            }
            let _ = write!(out, "{bg} \x1b[0m");
            at += 1;
        }
        next
    }

    fn draw(&mut self) -> io::Result<()> {
        let (rows, cols, side, gutter) = self.update_layout();
        let height = self.layout.2;
        let text_w = cols.saturating_sub(side + gutter).max(1);
        if self.tree.selected < self.tree.top && self.follow {
            self.tree.top = self.tree.selected;
        }
        self.tree.top = self.tree.top.max((self.tree.selected + 1).saturating_sub(height));
        let cx = screen_x(&self.buf.lines[self.cur.0], self.cur.1);
        if self.follow {
            self.top = self.top.min(self.cur.0).max((self.cur.0 + 1).saturating_sub(height));
        }
        self.left = self.left.min(cx).max((cx + 2).saturating_sub(text_w));

        let mut state = State::default();
        for line in &self.buf.lines[..self.top] {
            state = syntax::highlight(self.lang, line, state).1;
        }

        let mut out = String::from("\x1b[?25l\x1b[H");
        for y in 0..height {
            if side > 0 {
                self.draw_tree_row(&mut out, self.tree.top + y, side - 1);
            }
            let row = self.top + y;
            if let Some(line) = self.buf.lines.get(row) {
                state = self.draw_line(&mut out, row, line, state, gutter, text_w);
            } else {
                out.push_str("\x1b[90m~\x1b[0m");
            }
            out.push_str("\x1b[K\r\n");
        }

        let shown = short(&self.path, &self.home);
        let name: String = shown.display().to_string().chars().filter(|c| !c.is_control()).collect();
        let status = format!(
            " {}{}  {:?}  Ln {}, Col {}",
            name,
            if self.buf.dirty() { " [+]" } else { "" },
            self.lang,
            self.cur.0 + 1,
            cx + 1
        );
        // The clock sits at the right end of the status bar.
        let clock = format!(" {} ", term::clock());
        let room = cols.saturating_sub(clock.len());
        let status: String = status.chars().take(room).collect();
        let clock: String = clock.chars().take(cols).collect();
        let _ = write!(out, "\x1b[7m{status:<room$}{clock}\x1b[0m\r\n");
        let bottom = match (&self.naming, &self.opening, &self.search) {
            _ if self.asking.is_some() => {
                let ask = self.asking.as_ref().unwrap();
                ask.prompt(&self.home, self.has_unsaved_in(ask))
            }
            (Some(n), _, _) => n.prompt(&self.home),
            (_, Some(typed), _) => format!("Open folder: {typed}"),
            (_, _, Some(q)) => format!("Find: {q}"),
            _ => self.message.clone(),
        };
        out.extend(bottom.chars().take(cols.saturating_sub(1)));
        out.push_str("\x1b[K");
        if self.menu.is_some() {
            self.draw_menu(&mut out, self.cur.0.saturating_sub(self.top), side + gutter + cx - self.left, height, cols);
        }
        match &self.search {
            None if self.naming.is_some() || self.opening.is_some() || self.asking.is_some() => {
                let x = screen_x(&bottom.chars().collect::<Vec<_>>(), bottom.chars().count()) + 1;
                let _ = write!(out, "\x1b[{};{}H\x1b[?25h", rows, x.min(cols));
            }
            None if self.in_tree => {}
            Some(q) => {
                let x = 7 + screen_x(&q.chars().collect::<Vec<_>>(), q.chars().count());
                let _ = write!(out, "\x1b[{};{}H\x1b[?25h", rows, x.min(cols));
            }
            None if self.cur.0 < self.top || self.cur.0 >= self.top + height => {}
            None => {
                let _ = write!(out, "\x1b[{};{}H\x1b[?25h", self.cur.0 - self.top + 1, side + gutter + cx - self.left + 1);
            }
        }
        let mut so = io::stdout().lock();
        so.write_all(out.as_bytes())?;
        so.flush()
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    let full = |p: &Path| p.canonicalize().or_else(|_| std::path::absolute(p)).ok();
    !b.as_os_str().is_empty() && full(a) == full(b)
}

fn color(k: Kind) -> &'static str {
    match k {
        Kind::Normal => "\x1b[0m",
        Kind::Keyword => "\x1b[0;35m",
        Kind::Type => "\x1b[0;36m",
        Kind::Str => "\x1b[0;32m",
        Kind::Number => "\x1b[0;33m",
        Kind::Comment => "\x1b[0;90m",
        Kind::Preproc => "\x1b[0;34m",
    }
}
