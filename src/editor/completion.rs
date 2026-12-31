//! Suggestions: as you type, and on Ctrl+Space.

use super::*;
use crate::assist::tools;

/// A request to the language server that has not been answered yet.
pub(super) struct Want {
    path: PathBuf,
    row: usize,
    start: usize, // where the word being typed begins
    manual: bool,
}

/// News from the background search for a language server.
pub(super) struct ToolNews {
    lang: Lang,
    program: Option<PathBuf>,
    note: String,
}

/// Look for the server (and fetch rust-analyzer) without holding up typing.
fn search(lang: Lang, news: Sender<ToolNews>) {
    let tell = move |program, note: &str| {
        let _ = news.send(ToolNews {
            lang,
            program,
            note: note.into(),
        });
    };
    let name = if lang == Lang::Rust {
        "rust-analyzer"
    } else {
        "clangd"
    };
    if let Some(program) = tools::find(name) {
        return tell(Some(program), "");
    }
    if lang != Lang::Rust {
        return tell(None, "clangd not found; suggesting words from your files");
    }
    if std::env::var_os("RUSTEASE_NO_DOWNLOAD").is_some() {
        return tell(None, "rust-analyzer not found");
    }
    tell(None, "Downloading rust-analyzer for code completion...");
    match tools::install_rust_analyzer() {
        Ok(program) => tell(Some(program), "rust-analyzer is installed"),
        Err(e) => tell(None, &e),
    }
}

impl Editor {
    /// Tell the language server about this file, finding the server first.
    pub(super) fn sync_server(&mut self) {
        // Only Rust and C have language servers.
        if !self.assist || !matches!(self.lang, Lang::Rust | Lang::C) {
            return;
        }
        if !self.searched.contains(&self.lang) {
            self.searched.push(self.lang);
            let (lang, news) = (self.lang, self.tool_news.0.clone());
            std::thread::spawn(move || search(lang, news));
        }
        self.servers.sync(self.lang, &self.path, self.buf.text());
    }

    /// Collect answers that have arrived. True if the screen needs redrawing.
    pub(super) fn poll_assist(&mut self) -> bool {
        let mut changed = false;
        while let Ok(news) = self.tool_news.1.try_recv() {
            if let Some(program) = news.program {
                self.servers.set_program(news.lang, program);
                if news.lang == self.lang {
                    self.sync_server();
                }
            }
            if !news.note.is_empty() {
                self.message = news.note;
            }
            changed = true;
        }
        if let Some(items) = self.servers.poll() {
            self.show_items(items);
            changed = true;
        }
        changed
    }

    /// The part of the word to the left of the cursor, from column `start`.
    pub(super) fn typed(&self, start: usize) -> String {
        self.buf.lines[self.cur.0][start..self.cur.1]
            .iter()
            .collect()
    }

    fn word_start(&self) -> usize {
        let (row, col) = self.cur;
        col - self.buf.lines[row][..col]
            .iter()
            .rev()
            .take_while(|&&c| is_word(c))
            .count()
    }

    fn words(&self) -> Vec<Item> {
        let files = std::iter::once(&self.buf).chain(self.others.iter().map(|o| &o.buf));
        complete::words(files.map(|b| b.lines.as_slice()), self.lang)
    }

    /// Ask for suggestions. `manual` means Ctrl+Space; otherwise only after
    /// two letters, or after ".", "::" or "->".
    pub(super) fn complete(&mut self, manual: bool) {
        if self.vi.replaying {
            return; // "." types the same text again without suggestions
        }
        let (row, col) = self.cur;
        let start = self.word_start();
        let line = &self.buf.lines[row];
        let before = |n: usize| line[..col].iter().rev().nth(n).copied();
        let typed = self.typed(start);
        let member = before(0) == Some('.')
            || matches!(
                (before(1), before(0)),
                (Some(':'), Some(':')) | (Some('-'), Some('>'))
            );
        let long_enough =
            typed.chars().count() >= 2 && !typed.starts_with(|c: char| c.is_ascii_digit());
        self.want = None;
        if !manual
            && (!self.config.auto_complete || self.lang == Lang::Plain || !(member || long_enough))
        {
            return;
        }
        let utf16 = line[..col].iter().map(|c| c.len_utf16()).sum();
        // Other files may have unsaved changes the server should know about.
        for o in self
            .others
            .iter()
            .filter(|o| syntax::detect(&o.path) == self.lang)
        {
            if o.buf.dirty() {
                self.servers.sync(self.lang, &o.path, o.buf.text());
            }
        }
        self.sync_server();
        if self.servers.complete(self.lang, &self.path, row, utf16) {
            self.want = Some(Want {
                path: self.path.clone(),
                row,
                start,
                manual,
            });
        } else if manual || long_enough {
            self.show(
                Menu::new(self.words(), start, &typed, !manual),
                "words from your files",
            );
        }
    }

    /// The server has answered. Use it only if the cursor is still on that word.
    fn show_items(&mut self, items: Vec<Item>) {
        let Some(want) = self.want.take() else { return };
        let (row, col) = self.cur;
        if want.path != self.path
            || want.row != row
            || col < want.start
            || self.word_start() > want.start
            || self.in_tree
            || self.prompting()
        {
            return;
        }
        let typed = self.typed(want.start);
        if !typed.chars().all(is_word) {
            return;
        }
        let mut menu = Menu::new(items, want.start, &typed, !want.manual);
        let mut source = "from the language server";
        if menu.shown.is_empty() && (want.manual || !typed.is_empty()) {
            menu = Menu::new(self.words(), want.start, &typed, !want.manual);
            source = "words from your files";
        }
        self.show(menu, source);
    }

    fn show(&mut self, menu: Menu, source: &str) {
        if menu.shown.is_empty() {
            if !menu.auto {
                self.message = "No completions".into();
            }
            self.menu = None;
            return;
        }
        let keys = if menu.auto {
            "Tab accept"
        } else {
            "Enter/Tab accept"
        };
        self.message = format!("{keys}, Esc close ({source})");
        self.menu = Some(menu);
    }

    /// Keys while the menu is open. Returns false if the key still needs handling.
    pub(super) fn handle_menu(&mut self, key: &Key) -> bool {
        let Some(mut menu) = self.menu.take() else {
            return false;
        };
        match key {
            // Vi's habit: Ctrl+P goes up the list, as Ctrl+N goes down.
            Key::Ctrl('p') if self.config.vi_mode => {
                menu.auto = false;
                menu.step(-1);
            }
            Key::Up => {
                menu.auto = false;
                menu.step(-1);
            }
            Key::Down | Key::Complete => {
                menu.auto = false;
                menu.step(1);
            }
            Key::Esc => return true,
            // A popup that appeared by itself only takes Tab, until you pick with the arrows.
            Key::Enter if menu.auto => return false,
            Key::Enter | Key::Tab => {
                let (row, col) = self.cur;
                let insert = &menu.item(menu.selected).insert;
                if self.column.is_some() && !insert.contains('\n') {
                    self.complete_column(&self.typed(menu.start), insert);
                    return true;
                }
                self.column = None;
                let line = &self.buf.lines[row];
                let mut text: String = line[..menu.start].iter().collect();
                text.push_str(&menu.item(menu.selected).insert);
                let mut new: Vec<Vec<char>> = text
                    .split('\n')
                    .map(|l| l.trim_end_matches('\r').chars().collect())
                    .collect();
                let end = (row + new.len() - 1, new[new.len() - 1].len());
                new.last_mut().unwrap().extend_from_slice(&line[col..]);
                let (typed, insert) = (col - menu.start, menu.item(menu.selected).insert.clone());
                self.buf.replace(row, 1, new, self.cur, end);
                self.set_cursor(end);
                self.vi_accepted(typed, &insert);
                return true;
            }
            Key::Char(c) if is_word(*c) => {
                if !self.handle_column(key) {
                    let p = self.buf.insert(self.cur, &c.to_string());
                    self.set_cursor(p);
                }
                menu.filter(&self.typed(menu.start));
                menu.auto = true;
                self.menu = Some(menu).filter(|m| !m.shown.is_empty());
                self.complete(false);
                return true;
            }
            Key::Backspace if self.cur.1 > menu.start => {
                if !self.handle_column(key) {
                    let (row, col) = self.cur;
                    self.buf.delete((row, col - 1), self.cur, self.cur);
                    self.set_cursor((row, col - 1));
                }
                menu.filter(&self.typed(menu.start));
                self.menu = Some(menu);
                return true;
            }
            _ => return false,
        }
        self.menu = Some(menu);
        true
    }
}
