//! Compile the current file or project and find the first error.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::config::Build;
use crate::project::libs;
use crate::text::syntax::Lang;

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
pub fn job(lang: Lang, file: &Path, run: bool, settings: &Build) -> Option<Job> {
    let full = std::path::absolute(file).ok()?;
    match lang {
        Lang::Rust => {
            let root = full
                .ancestors()
                .skip(1)
                .find(|d| d.join("Cargo.toml").exists());
            if let Some(root) = root {
                let mut c = Command::new("cargo");
                c.args([if run { "run" } else { "build" }, "--message-format=short"]);
                if settings.release {
                    c.arg("--release");
                }
                if run && !settings.run_args.is_empty() {
                    c.arg("--").args(&settings.run_args);
                }
                Some(Job {
                    command: c,
                    dir: root.to_path_buf(),
                })
            } else {
                let mut job = single("rustc", &["--error-format=short"], &full)?;
                if settings.release {
                    job.command.arg("-O");
                }
                Some(job)
            }
        }
        Lang::C => {
            let flags: Vec<&str> = settings.c_flags.iter().map(String::as_str).collect();
            let mut job = single(&settings.c_compiler, &flags, &full)?;
            if settings.release {
                job.command.arg("-O2");
            }
            // Libraries go after the source file, or the linker ignores them.
            job.command.args(libs::c_flags(&full));
            Some(job)
        }
        Lang::Plain => None,
    }
}

fn single(compiler: &str, args: &[&str], full: &Path) -> Option<Job> {
    let mut c = Command::new(compiler);
    c.args(args).arg(full).arg("-o").arg(output_of(full));
    Some(Job {
        command: c,
        dir: file_dir(full),
    })
}

/// The program produced from a single source file.
pub fn output_of(full: &Path) -> PathBuf {
    full.with_extension(std::env::consts::EXE_EXTENSION)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs on Windows and Linux in the GitHub build.
    #[test]
    fn reads_line_and_message() {
        let dir = std::env::temp_dir().join(format!("rustease-err-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.c"), "").unwrap();
        let out =
            "a.c: In function 'main':\na.c:4:12: error: 'oops' undeclared\na.c:9:1: warning: x\n\
                   a.c:7:2: error[E0425]: cannot find value `y`\n";
        let found = errors(out, &dir);
        assert_eq!(found.len(), 2);
        assert_eq!(
            (found[0].row, found[0].col, found[0].text.as_str()),
            (3, 11, "'oops' undeclared")
        );
        assert_eq!(found[1].text, "cannot find value `y`");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn single_rust_file_builds_and_runs() {
        let dir = std::env::temp_dir().join(format!("rustease run {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("hello.rs");
        std::fs::write(&file, "fn main() { println!(\"Hello, world!\"); }").unwrap();
        let mut job = job(Lang::Rust, &file, true, &Build::default()).unwrap();
        assert!(job
            .command
            .current_dir(&job.dir)
            .status()
            .unwrap()
            .success());
        let out = Command::new(output_of(&file)).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "Hello, world!");
        std::fs::remove_dir_all(dir).unwrap();
    }
}

/// One compiler error. `row` and `col` count from zero.
#[derive(Debug, PartialEq)]
pub struct Problem {
    pub file: PathBuf,
    pub row: usize,
    pub col: usize,
    pub text: String,
}

/// Finds every "path:line:col: error: text" line (the format of gcc and of
/// cargo's short messages).
pub fn errors(output: &str, dir: &Path) -> Vec<Problem> {
    let parse = |l: &str| {
        let end = l.find(": error").or_else(|| l.find(": fatal error"))?;
        let mut parts = l[..end].rsplitn(3, ':');
        let col: usize = parts.next()?.parse().ok()?;
        let row: usize = parts.next()?.parse().ok()?;
        let file = dir.join(parts.next()?);
        // Skip past "error:" or "error[E0425]:" to the explanation.
        let text = l[end + 2..].split_once(": ").map_or(&l[end + 2..], |p| p.1);
        let text = text.chars().filter(|c| !c.is_control()).collect();
        file.is_file().then(|| Problem {
            file,
            row: row.saturating_sub(1),
            col: col.saturating_sub(1),
            text,
        })
    };
    output.lines().filter_map(parse).collect()
}
