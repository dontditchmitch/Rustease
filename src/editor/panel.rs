//! Keys for the file panel and its prompts.

use super::*;

impl Editor {
    pub(super) fn toggle_tree(&mut self) {
        if self.in_tree && !self.path.as_os_str().is_empty() {
            self.show_tree = false;
            self.in_tree = false;
        } else {
            self.tree.refresh();
            self.show_tree = true;
            self.in_tree = true;
            self.message =
                "n file  m folder  c Cargo project  r move  d delete  o open  h home".into();
        }
    }

    pub(super) fn handle_tree(&mut self, key: Key) {
        let page = terminal::size().0 as isize - 2;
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
            Key::Char('c') => self.ask_project(),
            Key::Char('d') | Key::Delete => self.ask_delete(),
            Key::Char('h') => self.tree = Tree::new(self.home.clone()),
            Key::Char(c @ ('n' | 'm')) => {
                self.naming = Some(Naming {
                    dir: self.tree.target_dir(),
                    folder: c == 'm',
                    name: String::new(),
                });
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

    pub(super) fn handle_naming(&mut self, key: Key) {
        let Some(mut n) = self.naming.take() else {
            return;
        };
        match key {
            Key::Esc => return,
            Key::Enter => {
                match self.tree.create(&n.dir, n.name.trim(), n.folder) {
                    Ok(path) if !n.folder => {
                        if self.switch_to(&path) {
                            self.in_tree = false;
                            self.message =
                                format!("Created {}", short(&path, &self.home).display());
                        }
                    }
                    Ok(path) => {
                        self.message = format!("Created {}", short(&path, &self.home).display())
                    }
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

    pub(super) fn open_folder(&mut self, typed: &str) {
        // Windows "Copy as path" puts quotes around the path.
        let typed = typed.trim().trim_matches('"');
        if typed.is_empty() {
            return;
        }
        // A short name means a folder in the main folder, if there is one.
        let inside = self.home.join(typed);
        let source = if inside.is_dir() {
            inside
        } else {
            PathBuf::from(typed)
        };
        match home::import(&source, &self.home) {
            Ok((folder, note)) => {
                self.tree = Tree::new(folder);
                self.message = note;
            }
            Err(e) => self.message = format!("Could not open folder: {e}"),
        }
    }

    pub(super) fn handle_opening(&mut self, key: Key) {
        let Some(mut typed) = self.opening.take() else {
            return;
        };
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
}
