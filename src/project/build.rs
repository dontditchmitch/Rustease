//! Compile the current file or project and find the first error.

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::config::Build;
use crate::project::libs;
use crate::text::syntax::Lang;

/// How to compile a file or project, and then how to run the result.
pub struct Job {
    pub build: Option<Command>, // None: nothing to do before running
    pub run: Command,
    pub dir: PathBuf,
}

fn file_dir(file: &Path) -> PathBuf {
    match file.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

/// None if the file is not something that can be built.
pub fn job(lang: Lang, file: &Path, settings: &Build) -> Option<Job> {
    let full = std::path::absolute(file).ok()?;
    if !matches!(lang, Lang::Rust | Lang::C) {
        return script(&full, settings);
    }
    match lang {
        Lang::Rust => match libs::cargo_root(&full) {
            Some(root) => Some(cargo(root, settings)),
            None => {
                let mut job = single("rustc", &["--error-format=short"], &full, settings);
                if settings.release {
                    job.build.iter_mut().for_each(|c| {
                        c.arg("-O");
                    });
                }
                Some(job)
            }
        },
        // Compiling a header would write its output over the program.
        Lang::C if full.extension().is_some_and(|e| e == "c") => {
            let flags: Vec<&str> = settings.c_flags.iter().map(String::as_str).collect();
            let mut job = single(&settings.c_compiler, &flags, &full, settings);
            if let Some(build) = &mut job.build {
                if settings.release {
                    build.arg("-O2");
                }
                // Libraries go after the source file, or the linker ignores them.
                build.args(libs::c_flags(&full));
            }
            Some(job)
        }
        _ => None,
    }
}

fn cargo(root: PathBuf, settings: &Build) -> Job {
    let mut build = Command::new("cargo");
    build.args(["build", "--message-format=short"]);
    // Running is separate so that the program's own error output is not captured.
    let mut run = Command::new("cargo");
    run.args(["run", "--quiet"]);
    if settings.release {
        build.arg("--release");
        run.arg("--release");
    }
    if !settings.run_args.is_empty() {
        run.arg("--").args(&settings.run_args);
    }
    Job {
        build: Some(build),
        run,
        dir: root,
    }
}

fn single(compiler: &str, args: &[&str], full: &Path, settings: &Build) -> Job {
    let program = output_of(full);
    let mut build = Command::new(compiler);
    build.args(args).arg(full).arg("-o").arg(&program);
    let mut run = Command::new(program);
    run.args(&settings.run_args);
    Job {
        build: Some(build),
        run,
        dir: file_dir(full),
    }
}

/// A script: it is run by the program named on its "#!" line, or else by the
/// one that goes with its extension.
fn script(full: &Path, settings: &Build) -> Option<Job> {
    let extension = full.extension().and_then(|e| e.to_str()).unwrap_or("");
    let mut words = shebang(full);
    if words.is_empty() {
        let usual: &[&str] = match extension {
            "sh" => &["sh"],
            "bash" => &["bash"],
            "ps1" => &["powershell", "-NoProfile", "-File"],
            "bat" | "cmd" if cfg!(windows) => &["cmd", "/C"],
            _ => return None,
        };
        words = usual.iter().map(|w| w.to_string()).collect();
    }
    let mut run = Command::new(&words[0]);
    run.args(&words[1..]).arg(full).args(&settings.run_args);
    // Shells can check the syntax without running anything.
    let shell = Path::new(&words[0])
        .file_stem()
        .is_some_and(|n| n == "sh" || n == "bash");
    let build = shell.then(|| {
        let mut check = Command::new(&words[0]);
        check.arg("-n").arg(full);
        check
    });
    Some(Job {
        build,
        run,
        dir: file_dir(full),
    })
}

/// The words of a first line such as "#!/usr/bin/env python3".
fn shebang(file: &Path) -> Vec<String> {
    let mut first = String::new();
    if let Ok(f) = std::fs::File::open(file) {
        let _ = BufReader::new(f.take(200)).read_line(&mut first);
    }
    let Some(rest) = first.strip_prefix("#!") else {
        return Vec::new();
    };
    let mut words: Vec<String> = rest.split_whitespace().map(String::from).collect();
    // Windows has no /usr/bin: find the program by name instead.
    if cfg!(windows) && !words.is_empty() {
        let program = words.remove(0);
        let name = program.rsplit('/').next().unwrap_or("").to_string();
        if name != "env" {
            words.insert(0, name);
        }
    }
    words
}

/// The program produced from a single source file.
fn output_of(full: &Path) -> PathBuf {
    full.with_extension(std::env::consts::EXE_EXTENSION)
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
    #[cfg(unix)]
    fn scripts_are_checked_and_run() {
        let dir = std::env::temp_dir().join(format!("rustease sh {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("hi.sh");
        std::fs::write(&file, "echo hi $1\n").unwrap();
        let settings = Build {
            run_args: vec!["there".into()],
            ..Build::default()
        };
        let mut found = job(Lang::Shell, &file, &settings).unwrap();
        assert!(found.build.unwrap().status().unwrap().success());
        let out = found.run.output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "hi there\n");
        // A "#!" line decides, whatever the file is called.
        let tool = dir.join("tool");
        std::fs::write(&tool, "#!/usr/bin/env sh\necho tool\n").unwrap();
        let out = job(Lang::Plain, &tool, &settings)
            .unwrap()
            .run
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "tool\n");
        assert!(job(Lang::Plain, &dir.join("notes.txt"), &settings).is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn headers_are_not_built() {
        let settings = Build::default();
        assert!(job(Lang::C, Path::new("a.h"), &settings).is_none());
        assert!(job(Lang::C, Path::new("a.c"), &settings).is_some());
    }

    #[test]
    fn single_rust_file_builds_and_runs() {
        let dir = std::env::temp_dir().join(format!("rustease run {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("hello.rs");
        std::fs::write(&file, "fn main() { println!(\"Hello, world!\"); }").unwrap();
        let mut job = job(Lang::Rust, &file, &Build::default()).unwrap();
        let build = job.build.as_mut().unwrap();
        assert!(build.current_dir(&job.dir).status().unwrap().success());
        let out = job.run.output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "Hello, world!");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
