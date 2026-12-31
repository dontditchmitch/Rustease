//! The shell prompt (Ctrl+P), and keeping open files in step with the disk.

use std::process::Command;

use super::*;

/// The command being typed, and the ones typed before.
#[derive(Default)]
pub(super) struct Prompt {
    pub line: Option<String>, // Some while the prompt is open
    history: Vec<String>,
    at: usize, // place in the history while pressing Up and Down
}

/// `command` run by `shell`, or by the system's own shell if that is empty.
/// An empty command starts the shell for typing into.
fn shell_command(shell: &str, command: &str) -> Command {
    let program = match shell {
        "" if cfg!(windows) => "cmd".into(),
        "" if command.is_empty() => std::env::var("SHELL").unwrap_or_else(|_| "sh".into()),
        "" => "sh".into(),
        chosen => chosen.to_string(),
    };
    let name = Path::new(&program)
        .file_stem()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let mut c = Command::new(&program);
    if command.is_empty() {
        return c;
    }
    match name.as_str() {
        "cmd" => {
            c.arg("/C");
            // cmd does its own reading of quotes, so hand the text over as typed.
            #[cfg(windows)]
            std::os::windows::process::CommandExt::raw_arg(&mut c, command);
            #[cfg(not(windows))]
            c.arg(command);
        }
        "powershell" | "pwsh" => {
            c.args(["-NoProfile", "-Command", command]);
        }
        _ => {
            c.args(["-c", command]);
        }
    }
    c
}

impl Editor {
    /// Commands run beside the current file, or in the folder picked in the panel.
    fn shell_dir(&self) -> PathBuf {
        if self.in_tree || !self.has_file() {
            return self.tree.target_dir();
        }
        std::path::absolute(&self.path)
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| self.home.clone())
    }

    pub(super) fn ask_shell(&mut self) {
        self.menu = None;
        self.shell.at = self.shell.history.len();
        self.shell.line = Some(String::new());
    }

    pub(super) fn shell_prompt(&self) -> String {
        format!(
            "Shell in {}: {}",
            short(&self.shell_dir(), &self.home).display(),
            self.shell.line.as_deref().unwrap_or_default()
        )
    }

    pub(super) fn handle_shell(&mut self, key: Key) {
        let Some(mut line) = self.shell.line.take() else {
            return;
        };
        match key {
            Key::Esc => return,
            Key::Enter => {
                let command = line.trim().to_string();
                if !command.is_empty() && self.shell.history.last() != Some(&command) {
                    self.shell.history.push(command.clone());
                }
                self.shell_pending = Some(command);
                return;
            }
            Key::Up | Key::Down => {
                let count = self.shell.history.len();
                self.shell.at = if key == Key::Up {
                    self.shell.at.saturating_sub(1)
                } else {
                    (self.shell.at + 1).min(count)
                };
                line = self
                    .shell
                    .history
                    .get(self.shell.at)
                    .cloned()
                    .unwrap_or_default();
            }
            key => type_into(&mut line, key),
        }
        self.shell.line = Some(line);
    }

    /// Run with the normal screen showing. An empty command opens a shell.
    pub(super) fn run_shell(&mut self, command: &str) {
        let dir = self.shell_dir();
        // Save first so the command sees, and does not overwrite, your edits.
        if !self.save_all() {
            println!("{}\nPress Enter to return.", self.message);
            return;
        }
        if command.is_empty() {
            println!("\nType \"exit\" to come back to Rustease.");
        } else {
            println!("\n$ {command}");
        }
        let status = shell_command(&self.config.build.shell, command)
            .current_dir(&dir)
            .status();
        self.message = match status {
            Ok(s) if s.success() => "Command finished".into(),
            Ok(s) => format!("Command ended: {s}"),
            Err(e) => format!("Could not start the shell: {e}"),
        };
        self.reload_open();
        println!("\n----- {} -----\nPress Enter to return.", self.message);
    }

    /// Read open files again after another program may have changed them.
    pub(super) fn reload_open(&mut self) {
        self.buf.reload(&self.path, self.cur);
        for o in &mut self.others {
            o.buf.reload(&o.path, o.cur);
            let row = o.cur.0.min(o.buf.lines.len() - 1);
            o.cur = (row, o.cur.1.min(o.buf.lines[row].len()));
            o.top = o.top.min(row);
        }
        self.anchor = None;
        self.column = None;
        self.set_cursor(self.cur);
        self.tree.refresh();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(unix)]
    fn commands_run_beside_the_file_and_changes_are_picked_up() {
        let dir = std::env::temp_dir().join(format!("rustease-shell-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        let mut e = Editor::blank(dir.clone(), false);
        e.switch_to(&dir.join("a.txt"));
        e.run_shell("echo two >> a.txt");
        assert_eq!(e.buf.text(), "one\ntwo\n");
        assert!(!e.buf.dirty());
        e.handle(Key::Ctrl('z'));
        assert_eq!(e.buf.text(), "one\n");
        e.run_shell("rm a.txt");
        assert_eq!(e.buf.text(), "one\n"); // saved first, and kept
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn history() {
        let mut e = Editor::blank(std::env::temp_dir(), false);
        e.handle(Key::Ctrl('p'));
        e.handle(Key::Paste("ls".into()));
        e.handle(Key::Enter);
        assert_eq!(e.shell_pending.take().as_deref(), Some("ls"));
        e.handle(Key::Ctrl('p'));
        e.handle(Key::Up);
        assert_eq!(e.shell.line.as_deref(), Some("ls"));
        e.handle(Key::Down);
        assert_eq!(e.shell.line.as_deref(), Some(""));
    }
}
