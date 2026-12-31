//! The editor: its state, key handling, cursor movement and search.

use std::fmt::Write as _;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender};

use crate::config::Config;

use crate::assist::complete::{self, is_word, Menu};
use crate::assist::lsp::{Item, Servers};
use crate::assist::tools;
use crate::project::build::{self, Problem};
use crate::project::home;
use crate::project::tree::Tree;
use crate::terminal;
use crate::terminal::input::{Key, Parser};
use crate::text::buffer::{Buffer, Pos};
use crate::text::syntax::{self, Kind, Lang, State};
use crate::update::{self, Release};

mod completion;
mod draw;
mod files;
mod libraries;
mod pairs;
mod panel;
mod run;
mod select;
mod shell;
mod vi;

/// Columns per tab; set from the settings file.
static TAB_WIDTH: AtomicUsize = AtomicUsize::new(4);

fn tab() -> usize {
    TAB_WIDTH.load(Ordering::Relaxed)
}

/// An open file that is not on screen right now.
struct Parked {
    buf: Buffer,
    path: PathBuf,
    cur: Pos,
    top: usize,
    left: usize,
}

impl Parked {
    fn new(buf: Buffer, path: PathBuf) -> Self {
        Parked {
            buf,
            path,
            cur: (0, 0),
            top: 0,
            left: 0,
        }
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

fn is_makefile(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("makefile"))
}

/// A path as shown on screen: starting at the main folder when it is inside it.
fn short<'a>(path: &'a Path, home: &Path) -> &'a Path {
    home.parent()
        .and_then(|p| path.strip_prefix(p).ok())
        .unwrap_or(path)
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
        format!(
            "New {kind} in {}{}: {}",
            dir.display(),
            std::path::MAIN_SEPARATOR,
            self.name
        )
    }
}

pub struct Editor {
    buf: Buffer,
    path: PathBuf, // empty when no file is open
    others: Vec<Parked>,
    tree: Tree,
    show_tree: bool,
    in_tree: bool, // keys go to the file panel
    config: Config,
    servers: Servers,
    assist: bool,        // false in tests: never start or download servers
    searched: Vec<Lang>, // languages whose server has been looked for
    tool_news: (Sender<completion::ToolNews>, Receiver<completion::ToolNews>),
    want: Option<completion::Want>,
    menu: Option<Menu>,
    updates: Receiver<Release>,
    update: Option<Release>,    // a newer version that can be installed
    naming: Option<Naming>,     // Some while asking for a new file or folder name
    opening: Option<String>,    // Some while asking which folder to open
    asking: Option<files::Ask>, // Some while a question is on the bottom line
    pending: Option<libraries::CargoJob>,
    shell: shell::Prompt,
    shell_pending: Option<String>, // a command for the main loop to run
    vi: vi::Vi,
    errors: Vec<Problem>, // from the last build
    error_at: usize,      // which one is being shown
    home: PathBuf,        // the main folder; the file panel stays inside it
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
    follow: bool,                  // scroll to keep the cursor visible
    layout: (usize, usize, usize), // file panel width, line number width, text rows
}

/// How many screen columns a character takes when it starts at column `x`.
fn width(c: char, x: usize) -> usize {
    match c {
        '\t' => tab() - x % tab(),
        // Japanese, Chinese, Korean and full-width forms use two columns.
        '\u{1100}'..='\u{115F}'
        | '\u{2E80}'..='\u{A4CF}'
        | '\u{AC00}'..='\u{D7A3}'
        | '\u{F900}'..='\u{FAFF}'
        | '\u{FE30}'..='\u{FE4F}'
        | '\u{FF00}'..='\u{FF60}'
        | '\u{FFE0}'..='\u{FFE6}'
        | '\u{20000}'..='\u{3FFFD}' => 2,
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
        ed.assist = true;
        let created = Config::create(&ed.home);
        ed.load_config();
        if let Err(e) = created {
            ed.message = format!("Could not create the settings file: {e}");
        }
        if !folder {
            ed.buf = Buffer::open(&path)?;
            ed.lang = syntax::detect(&path);
            ed.path = path;
            ed.sync_server();
        }
        if !note.is_empty() {
            ed.message = note;
        } else if ed.message.is_empty() {
            ed.message =
                "^E files  ^S save  ^Q quit  ^F find  F5 build  F6 run  F9 settings".into();
        }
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
            config: Config::default(),
            servers: Servers::default(),
            assist: false,
            searched: Vec::new(),
            tool_news: std::sync::mpsc::channel(),
            want: None,
            menu: None,
            updates: std::sync::mpsc::channel().1,
            update: None,
            naming: None,
            opening: None,
            asking: None,
            pending: None,
            shell: shell::Prompt::default(),
            shell_pending: None,
            vi: vi::Vi::default(),
            errors: Vec::new(),
            error_at: 0,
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
        self.vi_reset();
        let next = match self.others.iter().position(|o| same_file(path, &o.path)) {
            Some(i) => self.others.remove(i),
            None => match Buffer::open(path) {
                Ok(buf) => Parked::new(buf, path.to_path_buf()),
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
        self.lang = syntax::detect(&self.path);
        self.anchor = None;
        self.column = None;
        self.follow = true;
        self.top = next.top;
        self.left = next.left;
        self.set_cursor(next.cur);
        self.sync_server();
        true
    }

    fn unsaved(&self) -> usize {
        self.others.iter().filter(|o| o.buf.dirty()).count() + self.buf.dirty() as usize
    }

    /// Is there a file on screen?
    fn has_file(&self) -> bool {
        !self.path.as_os_str().is_empty()
    }

    /// Is a question or a text prompt open on the bottom line?
    fn prompting(&self) -> bool {
        self.asking.is_some()
            || self.opening.is_some()
            || self.naming.is_some()
            || self.search.is_some()
            || self.shell.line.is_some()
            || self.vi.command.is_some()
    }

    fn load_config(&mut self) {
        self.config = Config::load(&self.home);
        TAB_WIDTH.store(self.config.tab_width, Ordering::Relaxed);
        if !self.config.vi_mode {
            self.vi_reset();
        }
        if let Some(first) = self.config.problems.first() {
            let count = self.config.problems.len();
            self.message = format!("{count} problem(s) in settings, {first}");
        }
    }

    fn open_config(&mut self) {
        match Config::create(&self.home) {
            Ok(path) => {
                if self.switch_to(&path) {
                    self.in_tree = false;
                    self.message = "Settings apply when you save".into();
                }
            }
            Err(e) => self.message = format!("Could not open settings: {e}"),
        }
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

    fn line_len(&self, row: usize) -> usize {
        self.buf.lines[row].len()
    }

    fn set_cursor(&mut self, pos: Pos) {
        let row = pos.0.min(self.buf.lines.len() - 1);
        self.cur = (row, pos.1.min(self.line_len(row)));
        self.want_x = screen_x(&self.buf.lines[row], self.cur.1);
    }

    fn vertical(&mut self, delta: isize) {
        let row = self
            .cur
            .0
            .saturating_add_signed(delta)
            .min(self.buf.lines.len() - 1);
        self.cur = (row, col_at(&self.buf.lines[row], self.want_x));
    }

    fn save(&mut self) -> bool {
        match self.buf.save(&self.path) {
            Ok(()) => {
                self.message = format!("Saved {}", self.path.display());
                if same_file(&Config::path(&self.home), &self.path) {
                    self.message = "Settings saved and applied".into();
                    self.load_config();
                }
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
            Key::PageUp => self.vertical(-(terminal::size().0 as isize - 2)),
            Key::PageDown => self.vertical(terminal::size().0 as isize - 2),
            Key::Home => self.set_cursor((row, 0)),
            Key::End => self.set_cursor((row, usize::MAX)),
            _ => {}
        }
    }

    fn handle(&mut self, key: Key) {
        self.dispatch(key);
        self.vi_sync();
        self.vi_clamp();
    }

    fn dispatch(&mut self, key: Key) {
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
        if self.shell.line.is_some() {
            return self.handle_shell(key);
        }
        if self.vi.command.is_some() {
            return self.handle_command(key);
        }
        if key != Key::Ctrl('q') {
            self.quit_armed = false;
        }
        if self.vi_key(&key) || self.handle_menu(&key) {
            return;
        }
        if key == Key::Ctrl('u') {
            return self.install_update();
        }
        if key == Key::Ctrl('k') {
            return self.ask_library();
        }
        if key == Key::F(4) {
            let found =
                |name| tools::find(name).map_or("not found".into(), |p| p.display().to_string());
            self.message = format!(
                "rust-analyzer: {}  |  clangd: {}",
                found("rust-analyzer"),
                found("clangd")
            );
            return;
        }
        if key == Key::Ctrl('p') {
            return self.ask_shell();
        }
        if key == Key::F(9) {
            return self.open_config();
        }
        if key == Key::F(8) {
            return self.show_error(self.error_at + 1);
        }
        if key == Key::Ctrl('e') {
            return self.toggle_tree();
        }
        if key != Key::Ctrl('q') {
            if self.in_tree {
                return self.handle_tree(key);
            }
            if !self.has_file() || self.handle_selection(&key) {
                return;
            }
        }
        let (row, col) = self.cur;
        match key {
            Key::Ctrl('q') => {
                if self.unsaved() > 0 && !self.quit_armed {
                    self.quit_armed = true;
                    self.message = format!(
                        "{} unsaved file(s)! ^Q again to discard, or save with ^S.",
                        self.unsaved()
                    );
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
            Key::Complete => self.complete(true),
            Key::Char(c) => {
                self.type_char(c);
                self.complete(false);
            }
            Key::Paste(s) => {
                let p = self.buf.insert(self.cur, &s);
                self.set_cursor(p);
            }
            Key::Tab => {
                let text = if is_makefile(&self.path) {
                    "\t".to_string()
                } else {
                    " ".repeat(tab() - screen_x(&self.buf.lines[row], col) % tab())
                };
                let p = self.buf.insert(self.cur, &text);
                self.set_cursor(p);
            }
            Key::Enter => {
                let line = &self.buf.lines[row];
                let mut indent: String = line[..col]
                    .iter()
                    .take_while(|c| **c == ' ' || **c == '\t')
                    .collect();
                let opens = line[..col].iter().rev().find(|c| !c.is_whitespace()) == Some(&'{');
                let closes = line.get(col) == Some(&'}');
                let outer = indent.clone();
                if opens {
                    indent.push_str(&" ".repeat(tab()));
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
                if self.delete_pair() {
                } else if col > 0 {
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
            Key::Left
            | Key::Right
            | Key::Up
            | Key::Down
            | Key::PageUp
            | Key::PageDown
            | Key::Home
            | Key::End => self.move_cursor(&key),
            _ => {}
        }
    }

    fn handle_search(&mut self, key: Key) {
        let Some(mut q) = self.search.take() else {
            return;
        };
        match key {
            Key::Esc => return,
            Key::Enter => {
                self.last_search = q;
                // Vi's "/" looks past the cursor; Ctrl+F includes it.
                return self.find(self.config.vi_mode);
            }
            key => type_into(&mut q, key),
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
            let from = if step == 0 {
                self.cur.1 + skip as usize
            } else {
                0
            };
            let line = &self.buf.lines[row];
            if let Some(col) = (from..line.len()).find(|&c| line[c..].starts_with(&q)) {
                self.set_cursor((row, col));
                self.message = if self.config.vi_mode {
                    "n finds the next match, N the one before".into()
                } else {
                    "^G finds the next match".into()
                };
                return;
            }
        }
        self.message = format!("Not found: {}", self.last_search);
    }

    /// Search backwards, wrapping around.
    fn find_back(&mut self) {
        let q: Vec<char> = self.last_search.chars().collect();
        if q.is_empty() {
            return;
        }
        let total = self.buf.lines.len();
        for step in 0..=total {
            let row = (self.cur.0 + total - step % total) % total;
            let line = &self.buf.lines[row];
            let end = if step == 0 { self.cur.1 } else { line.len() };
            if let Some(col) = (0..end.min(line.len()))
                .rev()
                .find(|&c| line[c..].starts_with(&q))
            {
                return self.set_cursor((row, col));
            }
        }
        self.message = format!("Not found: {}", self.last_search);
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    let full = |p: &Path| p.canonicalize().or_else(|_| std::path::absolute(p)).ok();
    !b.as_os_str().is_empty() && full(a) == full(b)
}
