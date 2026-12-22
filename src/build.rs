//! Compile the current file or project and find the first error.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::syntax::Lang;

pub struct Job {
    pub command: Command,
    pub dir: PathBuf,
}

fn file_dir(file: &Path) -> PathBuf {
    match file.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

/// `run` = build and then run the program.
pub fn job(lang: Lang, file: &Path, run: bool) -> Option<Job> {
    let full = std::path::absolute(file).ok()?;
    match lang {
        Lang::Rust => {
            let root = full.ancestors().skip(1).find(|d| d.join("Cargo.toml").exists());
            if let Some(root) = root {
                let mut c = Command::new("cargo");
                c.args([if run { "run" } else { "build" }, "--message-format=short"]);
                Some(Job { command: c, dir: root.to_path_buf() })
            } else {
                single("rustc", &["--error-format=short"], &full)
            }
        }
        Lang::C => single("gcc", &["-Wall", "-Wextra", "-g"], &full),
        Lang::Plain => None,
    }
}

fn single(compiler: &str, args: &[&str], full: &Path) -> Option<Job> {
    let mut c = Command::new(compiler);
    c.args(args).arg(full).arg("-o").arg(output_of(full));
    Some(Job { command: c, dir: file_dir(full) })
}

/// The program produced from a single source file.
pub fn output_of(full: &Path) -> PathBuf {
    full.with_extension(std::env::consts::EXE_EXTENSION)
}

/// Finds "path:line:col: error..." (the format of gcc and cargo's short messages).
/// Returns the file, and the zero-based row and column.
pub fn first_error(output: &str, dir: &Path) -> Option<(PathBuf, usize, usize)> {
    output.lines().find_map(|l| {
        let end = l.find(": error").or_else(|| l.find(": fatal error"))?;
        let mut parts = l[..end].rsplitn(3, ':');
        let col: usize = parts.next()?.parse().ok()?;
        let row: usize = parts.next()?.parse().ok()?;
        let path = dir.join(parts.next()?);
        path.is_file().then(|| (path, row.saturating_sub(1), col.saturating_sub(1)))
    })
}
