//! The main loop, building and updating.

use std::io::Read as _;
use std::process::{Command, ExitStatus, Stdio};

use super::files::Ask;
use super::*;
use crate::project::libs;

impl Editor {
    /// Go to an error from the last build and say where it is.
    pub(super) fn show_error(&mut self, index: usize) {
        if self.errors.is_empty() {
            self.message = "No errors from the last build".into();
            return;
        }
        self.error_at = index % self.errors.len();
        let e = &self.errors[self.error_at];
        let (file, row, col, text) = (e.file.clone(), e.row, e.col, e.text.clone());
        if !self.switch_to(&file) {
            return;
        }
        self.set_cursor((row, col));
        self.in_tree = false;
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        let count = self.errors.len();
        let next = if count > 1 { "  (F8: next)" } else { "" };
        self.message = format!(
            "Error {}/{count}, {name} line {}: {text}{next}",
            self.error_at + 1,
            row + 1
        );
    }

    pub fn run(&mut self) -> io::Result<()> {
        terminal::survive_ctrl_c();
        let mut raw = terminal::RawMode::new()?;
        let mut parser = Parser::default();
        while !self.done {
            self.poll_assist();
            self.draw()?;
            if !self.wait_for_input()? {
                continue; // something on screen changed: draw it
            }
            for pressed in parser.feed(&terminal::read_input()?) {
                // Apply the key bindings from the settings file.
                let translated = if self.vi_takes(&pressed) {
                    Some(pressed)
                } else {
                    self.config.translate(pressed)
                };
                let Some(key) = translated else {
                    continue;
                };
                match key {
                    Key::Ctrl('o') if !self.prompting() => {
                        raw = self.on_normal_screen(raw, |_| {
                            println!("\nPress Enter to return to the editor.");
                        })?;
                    }
                    Key::F(5 | 6) if !self.prompting() => {
                        raw = self.on_normal_screen(raw, |e| e.build(key == Key::F(6)))?;
                    }
                    _ => self.handle(key),
                }
                if let Some(job) = self.pending.take() {
                    raw = self.on_normal_screen(raw, |e| e.run_cargo(job))?;
                }
                if let Some(command) = self.shell_pending.take() {
                    raw = self.on_normal_screen(raw, |e| e.run_shell(&command))?;
                }
                if self.done {
                    break;
                }
            }
        }
        Ok(())
    }

    /// Leave the editor screen (which still holds the last output), do
    /// something that prints, wait for Enter, and come back.
    fn on_normal_screen(
        &mut self,
        raw: terminal::RawMode,
        work: impl FnOnce(&mut Self),
    ) -> io::Result<terminal::RawMode> {
        drop(raw);
        work(self);
        io::stdin().read_line(&mut String::new())?;
        let raw = terminal::RawMode::new()?;
        self.draw()?;
        Ok(raw)
    }

    /// Wait for a key, giving up when the screen needs redrawing anyway.
    pub(super) fn wait_for_input(&mut self) -> io::Result<bool> {
        let seen = (self.clock_text(), terminal::size());
        loop {
            // Look more often while a suggestion is on its way.
            if terminal::wait_input(if self.want.is_some() { 20 } else { 200 })? {
                return Ok(true);
            }
            if self.poll_assist() {
                return Ok(false);
            }
            if let Ok(release) = self.updates.try_recv() {
                let how = if self.config.vi_mode {
                    "Type :update"
                } else {
                    "Press Ctrl+U"
                };
                self.message = format!(
                    "Version {} is available. {how} to install it.",
                    release.version
                );
                self.update = Some(release);
                return Ok(false);
            }
            if (self.clock_text(), terminal::size()) != seen {
                return Ok(false);
            }
        }
    }

    pub(super) fn build(&mut self, run: bool) {
        self.menu = None;
        if !self.save_all() {
            println!("{}\nPress Enter to return.", self.message);
            return;
        }
        let Some(job) = build::job(self.lang, &self.path, &self.config.build) else {
            println!("Only .rs, .c and script files can be run.\nPress Enter to return.");
            return;
        };
        self.compile(job, run);
        self.reload_open(); // the program may have changed an open file
        println!(
            "\n----- {} -----\nPress Enter to return. Ctrl+O in the editor shows this again.",
            self.message
        );
    }

    /// Compile, note any errors, and run the program if asked to.
    fn compile(&mut self, mut job: build::Job, run: bool) {
        self.errors.clear();
        let Some(mut build) = job.build.take() else {
            if run {
                self.run_program(job);
            } else {
                self.message = "Nothing to build. F6 runs this script.".into();
            }
            return;
        };
        let cargo = build.get_program() == "cargo";
        let script = self.lang != Lang::Rust && self.lang != Lang::C;
        println!("\n----- building -----");
        let (status, output) = match echo_errors(build.current_dir(&job.dir)) {
            Ok(done) => done,
            Err(e) => {
                self.message = format!("Could not start the compiler: {e}");
                return;
            }
        };
        self.errors = build::errors(&output, &job.dir);
        if !self.errors.is_empty() {
            self.show_error(0);
        } else if !status.success() {
            self.message = format!("Failed: {status}");
        }
        if !status.success() {
            if cargo {
                if let Some(name) = libs::missing_crate(&output, &job.dir) {
                    self.asking = Some(Ask::AddCrate { dir: job.dir, name });
                }
            } else if libs::not_installed(&output) {
                self.message = "A C library is not installed on this computer".into();
            }
        } else if run {
            self.run_program(job);
        } else if script {
            self.message = "No syntax errors. F6 runs the script.".into();
        } else if self.errors.is_empty() {
            self.message = "Built OK. F5 only builds: press F6 (or Ctrl+R) to run it.".into();
        }
    }

    fn run_program(&mut self, mut job: build::Job) {
        println!("----- program output -----");
        let _ = io::stdout().flush();
        self.message = match job.run.current_dir(&job.dir).status() {
            Ok(s) => format!("Program ended: {s}"),
            Err(e) => format!("Could not run: {e}"),
        };
    }

    pub(super) fn install_update(&mut self) {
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
}

/// Run a compiler, showing its messages as they arrive and also keeping them.
/// Its input and normal output stay attached to the terminal.
fn echo_errors(command: &mut Command) -> io::Result<(ExitStatus, String)> {
    let mut child = command.stderr(Stdio::piped()).spawn()?;
    let mut all = Vec::new();
    if let Some(mut errors) = child.stderr.take() {
        let mut chunk = [0u8; 4096];
        loop {
            let n = errors.read(&mut chunk)?;
            if n == 0 {
                break;
            }
            io::stderr().write_all(&chunk[..n])?;
            all.extend_from_slice(&chunk[..n]);
        }
    }
    Ok((child.wait()?, String::from_utf8_lossy(&all).into_owned()))
}
