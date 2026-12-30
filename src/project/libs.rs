//! Libraries: Cargo dependencies for Rust, linker flags for C.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The C libraries a folder's programs use, one name per line.
pub const LIST: &str = "rustease-libs.txt";

/// Headers whose library has to be named when linking.
const KNOWN: &[(&str, &str)] = &[
    ("math.h", "-lm"),
    ("pthread.h", "-pthread"),
    ("zlib.h", "-lz"),
    ("sqlite3.h", "-lsqlite3"),
    ("curl/curl.h", "-lcurl"),
    ("ncurses.h", "-lncurses"),
    ("curses.h", "-lncurses"),
    ("SDL2/SDL.h", "-lSDL2"),
    ("openssl/sha.h", "-lcrypto"),
    ("openssl/ssl.h", "-lssl"),
    ("winsock2.h", "-lws2_32"),
];

/// The folder of the Cargo project that `path` belongs to.
pub fn cargo_root(path: &Path) -> Option<PathBuf> {
    let full = std::path::absolute(path).ok()?;
    full.ancestors()
        .find(|d| d.join("Cargo.toml").is_file())
        .map(Path::to_path_buf)
}

/// Flags implied by the `#include <...>` lines of a C file.
fn detected(source: &str) -> Vec<&'static str> {
    let mut flags = Vec::new();
    for line in source.lines() {
        let Some(rest) = line.trim_start().strip_prefix('#') else {
            continue;
        };
        let Some(rest) = rest.trim_start().strip_prefix("include") else {
            continue;
        };
        let header = rest
            .trim_start()
            .trim_start_matches(['<', '"'])
            .split(['>', '"'])
            .next()
            .unwrap_or("");
        if let Some((_, flag)) = KNOWN.iter().find(|k| k.0 == header) {
            if !flags.contains(flag) {
                flags.push(flag);
            }
        }
    }
    flags
}

fn valid(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_.+-".contains(c))
}

pub fn listed(dir: &Path) -> Vec<String> {
    let text = fs::read_to_string(dir.join(LIST)).unwrap_or_default();
    text.lines()
        .map(str::trim)
        .filter(|l| valid(l))
        .map(str::to_string)
        .collect()
}

/// Handle "add name..." or "remove name..." for the C files in `dir`.
pub fn change_c(dir: &Path, command: &str) -> io::Result<String> {
    let mut words = command.split_whitespace();
    let action = words.next().unwrap_or("");
    let names: Vec<&str> = words.map(|w| w.strip_prefix("-l").unwrap_or(w)).collect();
    if !matches!(action, "add" | "remove") || names.is_empty() || !names.iter().all(|n| valid(n)) {
        return Err(io::Error::other("type: add NAME or remove NAME"));
    }
    let mut list = listed(dir);
    if action == "remove" {
        if let Some(missing) = names.iter().find(|n| !list.iter().any(|l| l == *n)) {
            return Err(io::Error::other(format!(
                "{missing} was not added here (#include lines link automatically)"
            )));
        }
    }
    list.retain(|l| !names.contains(&l.as_str()));
    if action == "add" {
        list.extend(names.iter().map(|n| n.to_string()));
    }
    fs::write(
        dir.join(LIST),
        list.iter().map(|l| format!("{l}\n")).collect::<String>(),
    )?;
    let done = if action == "add" { "Added" } else { "Removed" };
    Ok(format!(
        "{done} {} (C libraries are linked, not installed)",
        names.join(", ")
    ))
}

/// Everything to put after the source file on the gcc command line.
pub fn c_flags(file: &Path) -> Vec<String> {
    let mut flags: Vec<String> = Vec::new();
    for name in file.parent().map(listed).unwrap_or_default() {
        // pkg-config knows the right flags for many libraries.
        let found = Command::new("pkg-config")
            .args(["--cflags", "--libs", &name])
            .output()
            .ok()
            .filter(|o| o.status.success());
        match found {
            Some(o) => flags.extend(
                String::from_utf8_lossy(&o.stdout)
                    .split_whitespace()
                    .map(str::to_string),
            ),
            None => flags.push(format!("-l{name}")),
        }
    }
    for flag in detected(&fs::read_to_string(file).unwrap_or_default()) {
        if !flags.iter().any(|f| f == flag) {
            flags.push(flag.to_string());
        }
    }
    flags
}

/// A library named in a Rust compiler error that Cargo does not know yet.
pub fn missing_crate(errors: &str, root: &Path) -> Option<String> {
    const SIGNS: [&str; 5] = [
        "unlinked crate `",
        "module or crate `",
        "undeclared crate or module `",
        "unresolved import `",
        "can't find crate for `",
    ];
    let manifest = fs::read_to_string(root.join("Cargo.toml")).ok()?;
    errors
        .lines()
        .filter(|l| l.contains("error"))
        .find_map(|line| {
            let rest = SIGNS.iter().find_map(|s| line.split_once(s).map(|p| p.1))?;
            let name = rest.split(['`', ':']).next()?;
            let looks_like_crate = name.starts_with(|c: char| c.is_ascii_lowercase())
                && name
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
            let builtin =
                ["crate", "self", "super", "std", "core", "alloc", "test"].contains(&name);
            let own_module = root.join("src").join(format!("{name}.rs")).exists()
                || root.join("src").join(name).is_dir();
            let already = manifest.lines().any(|l| {
                let key = l
                    .split(['=', '.'])
                    .next()
                    .unwrap_or("")
                    .trim()
                    .replace('-', "_");
                key == name
            });
            (looks_like_crate && !builtin && !own_module && !already).then(|| name.to_string())
        })
}

/// True if gcc failed because a library is not on this computer.
pub fn not_installed(errors: &str) -> bool {
    errors.contains("cannot find -l")
        || (errors.contains("fatal error") && errors.contains(".h: No such file"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn c_libraries() {
        let dir = std::env::temp_dir().join(format!("rustease-libs-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.c");
        fs::write(&file, "#include <stdio.h>\n # include <math.h>\n").unwrap();
        assert_eq!(c_flags(&file), ["-lm"]);
        change_c(&dir, "add -lfoo_nope").unwrap();
        assert_eq!(c_flags(&file), ["-lfoo_nope", "-lm"]);
        assert!(change_c(&dir, "add ;rm").is_err());
        assert!(change_c(&dir, "remove other").is_err());
        change_c(&dir, "remove foo_nope").unwrap();
        assert!(listed(&dir).is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn finds_missing_crates_only() {
        let dir = std::env::temp_dir().join(format!("rustease-miss-{}", std::process::id()));
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("src/util.rs"), "").unwrap();
        fs::write(dir.join("Cargo.toml"), "[dependencies]\nserde = \"1\"\n").unwrap();
        let find = |e: &str| missing_crate(e, &dir);
        assert_eq!(
            find("src/main.rs:1:5: error[E0432]: unresolved import `rand`").as_deref(),
            Some("rand")
        );
        assert_eq!(
            find("x: error[E0433]: cannot find module or crate `regex` in this scope").as_deref(),
            Some("regex")
        );
        assert_eq!(find("x: error: unresolved import `util`"), None);
        assert_eq!(find("x: error: unresolved import `serde::Nope`"), None);
        assert_eq!(
            find("x: error: cannot find module or crate `HashMap`"),
            None
        );
        fs::remove_dir_all(dir).unwrap();
    }
}
