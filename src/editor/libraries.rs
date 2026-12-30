//! New Cargo projects, and adding or removing libraries.

use std::path::{Path, PathBuf};
use std::process::Command;

use super::files::Ask;
use super::*;
use crate::project::libs;

/// A cargo command waiting for the main loop, which owns the terminal.
pub(super) struct CargoJob {
    pub dir: PathBuf,
    pub args: Vec<String>,
    open: Option<PathBuf>, // file to open if it succeeds
}

impl Editor {
    /// The file or folder that Ctrl+K is about.
    fn library_target(&self) -> PathBuf {
        if self.in_tree || self.path.as_os_str().is_empty() {
            self.tree.target_dir()
        } else {
            std::path::absolute(&self.path).unwrap_or_else(|_| self.path.clone())
        }
    }

    pub(super) fn ask_library(&mut self) {
        let target = self.library_target();
        let c_folder = if target.is_dir() {
            Some(target.clone()).filter(|d| has_c_files(d))
        } else {
            target
                .parent()
                .map(Path::to_path_buf)
                .filter(|_| syntax::detect(&target.to_string_lossy()) == Lang::C)
        };
        let is_c = syntax::detect(&target.to_string_lossy()) == Lang::C;
        match (libs::cargo_root(&target), c_folder) {
            (Some(root), _) if !is_c => {
                self.asking = Some(Ask::Library {
                    dir: root,
                    c: false,
                    text: "add ".into(),
                })
            }
            (_, Some(dir)) => {
                self.asking = Some(Ask::Library {
                    dir,
                    c: true,
                    text: "add ".into(),
                })
            }
            _ => {
                self.message =
                    "Open a .c file or a Cargo project first (c in the file panel makes one)".into()
            }
        }
    }

    pub(super) fn library_command(&mut self, dir: PathBuf, c: bool, text: &str) {
        if c {
            self.message = match libs::change_c(&dir, text) {
                Ok(done) => done,
                Err(e) => format!("Not changed: {e}"),
            };
            self.tree.refresh();
            return;
        }
        let args: Vec<String> = text.split_whitespace().map(str::to_string).collect();
        if args.len() < 2 || !matches!(args[0].as_str(), "add" | "remove") {
            self.message = "Type: add NAME or remove NAME".into();
            return;
        }
        self.pending = Some(CargoJob {
            dir,
            args,
            open: None,
        });
    }

    pub(super) fn ask_project(&mut self) {
        let dir = self.tree.target_dir();
        if libs::cargo_root(&dir).is_some() {
            self.message = "You are inside a Cargo project; select a folder outside it".into();
            return;
        }
        self.asking = Some(Ask::Project {
            dir,
            text: String::new(),
        });
    }

    /// `text` is a name, optionally followed by --lib.
    pub(super) fn new_project(&mut self, dir: PathBuf, text: &str) {
        let words: Vec<&str> = text.split_whitespace().collect();
        let (name, lib) = match words[..] {
            [name] => (name, false),
            [name, "--lib"] | ["--lib", name] => (name, true),
            _ => {
                return self.message = "Type a name without spaces, and --lib for a library".into()
            }
        };
        if name.starts_with('-') || name.contains(['/', '\\']) || dir.join(name).exists() {
            self.message = "Choose a new, plain name".into();
            return;
        }
        let mut args = vec!["new".to_string(), name.to_string()];
        if lib {
            args.push("--lib".into());
        }
        let open = dir
            .join(name)
            .join("src")
            .join(if lib { "lib.rs" } else { "main.rs" });
        self.pending = Some(CargoJob {
            dir,
            args,
            open: Some(open),
        });
    }

    /// Run with the normal screen showing, so cargo's output is visible.
    pub(super) fn run_cargo(&mut self, job: CargoJob) {
        // Save first so cargo sees, and does not overwrite, unsaved edits.
        if !self.save_all() {
            println!("{}\nPress Enter to return.", self.message);
            return;
        }
        println!("\n----- cargo {} -----", job.args.join(" "));
        // The language server must reread the project afterwards.
        self.servers.restart();
        let status = Command::new("cargo")
            .args(&job.args)
            .current_dir(&job.dir)
            .status();
        self.message = match status {
            Ok(s) if s.success() => format!("cargo {} finished", job.args[0]),
            Ok(s) => format!("cargo {} failed: {s}", job.args[0]),
            Err(e) => format!("Could not run cargo: {e}"),
        };
        self.reload(&job.dir.join("Cargo.toml"));
        self.tree.refresh();
        if let Some(file) = job.open.filter(|f| f.exists()) {
            if self.switch_to(&file) {
                self.tree.reveal(&file);
                self.in_tree = false;
            }
        }
        println!("\n----- {} -----\nPress Enter to return.", self.message);
    }

    /// Read a file again after another program changed it.
    fn reload(&mut self, file: &Path) {
        let open = std::iter::once((&self.path, &mut self.buf))
            .chain(self.others.iter_mut().map(|o| (&o.path, &mut o.buf)));
        for (path, buf) in open {
            if same_file(file, path) {
                if let Ok(fresh) = Buffer::open(path) {
                    *buf = fresh;
                }
            }
        }
        self.anchor = None;
        self.column = None;
        self.set_cursor(self.cur);
    }
}

fn has_c_files(dir: &Path) -> bool {
    let is_c = |e: std::fs::DirEntry| e.path().extension().is_some_and(|x| x == "c");
    std::fs::read_dir(dir).is_ok_and(|d| d.flatten().any(is_c))
}
