//! Opening and using the completion menu.

use super::*;

impl Editor {
    /// Tell the language server about this file, so it can start reading the project.
    pub(super) fn sync_server(&mut self) {
        if self.lang != Lang::Plain {
            self.servers.sync(self.lang, &self.path, self.buf.text());
        }
    }

    /// The part of the word to the left of the cursor, from column `start`.
    pub(super) fn typed(&self, start: usize) -> String {
        self.buf.lines[self.cur.0][start..self.cur.1].iter().collect()
    }

    pub(super) fn open_menu(&mut self) {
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
    pub(super) fn handle_menu(&mut self, key: &Key) -> bool {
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
}
