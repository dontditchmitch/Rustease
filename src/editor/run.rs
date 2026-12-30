//! The main loop, building and updating.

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
                let Some(key) = self.config.translate(pressed) else {
                    continue;
                };
                match key {
                    Key::Ctrl('o')
                        if self.search.is_none()
                            && self.naming.is_none()
                            && self.opening.is_none()
                            && self.asking.is_none() =>
                    {
                        drop(raw); // the normal screen still holds the last output
                        println!("\nPress Enter to return to the editor.");
                        io::stdin().read_line(&mut String::new())?;
                        raw = terminal::RawMode::new()?;
                        self.draw()?;
                    }
                    Key::F(5) | Key::Ctrl('b') | Key::F(6) | Key::Ctrl('r')
                        if self.search.is_none()
                            && self.naming.is_none()
                            && self.opening.is_none()
                            && self.asking.is_none() =>
                    {
                        let run = matches!(key, Key::F(6) | Key::Ctrl('r'));
                        drop(raw); // give the normal screen to the compiler
                        self.build(run);
                        io::stdin().read_line(&mut String::new())?; // "press Enter"
                        raw = terminal::RawMode::new()?;
                        self.draw()?;
                    }
                    _ => self.handle(key),
                }
                if let Some(job) = self.pending.take() {
                    drop(raw);
                    self.run_cargo(job);
                    io::stdin().read_line(&mut String::new())?;
                    raw = terminal::RawMode::new()?;
                    self.draw()?;
                }
                if self.done {
                    break;
                }
            }
        }
        Ok(())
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
                self.message = format!(
                    "Version {} is available. Press Ctrl+U to install it.",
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
        let Some(mut job) = build::job(self.lang, &self.path, run, &self.config.build) else {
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
                // The exe path below must be worked out from the file that was built.
                let built = self.path.clone();
                self.errors = build::errors(&errors, &job.dir);
                if self.errors.is_empty() {
                    self.message = if status.success() {
                        "Finished OK".into()
                    } else {
                        format!("Failed: {status}")
                    };
                } else {
                    self.show_error(0);
                }
                if !status.success() {
                    if cargo {
                        if let Some(name) = libs::missing_crate(&errors, &job.dir) {
                            self.asking = Some(Ask::AddCrate {
                                dir: job.dir.clone(),
                                name,
                            });
                        }
                    } else if libs::not_installed(&errors) {
                        self.message = "A C library is not installed on this computer".into();
                    }
                }
                if run && !cargo && status.success() {
                    println!("----- program output -----");
                    let _ = io::stdout().flush();
                    let exe = build::output_of(&std::path::absolute(&built).unwrap_or_default());
                    match std::process::Command::new(exe)
                        .args(&self.config.build.run_args)
                        .current_dir(&job.dir)
                        .status()
                    {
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
        println!(
            "\n----- {} -----\nPress Enter to return. Ctrl+O in the editor shows this again.",
            self.message
        );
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
