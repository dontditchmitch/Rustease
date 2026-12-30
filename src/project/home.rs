//! The main folder that holds everything made in Rustease.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const LIMIT: u32 = 20_000; // refuse to copy anything bigger than this many items

/// RUSTEASE_HOME if set, otherwise "RusteaseProjects" in the user's folder.
pub fn dir() -> io::Result<PathBuf> {
    let var = |name| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let path = var("RUSTEASE_HOME")
        .or_else(|| {
            var(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                .map(|h| h.join("RusteaseProjects"))
        })
        .ok_or_else(|| io::Error::other("could not find your user folder; set RUSTEASE_HOME"))?;
    fs::create_dir_all(&path)?;
    std::path::absolute(path)
}

/// Bring a folder into the main folder. Returns where it now is and a note.
/// The original is never changed, and nothing is ever overwritten.
pub fn import(source: &Path, home: &Path) -> io::Result<(PathBuf, String)> {
    let from = source.canonicalize()?;
    let base = home.canonicalize()?;
    if !from.is_dir() {
        return Err(io::Error::other("that is not a folder"));
    }
    if let Ok(inside) = from.strip_prefix(&base) {
        return Ok((home.join(inside), String::new()));
    }
    if base.starts_with(&from) {
        return Err(io::Error::other(
            "that folder contains the main folder, so it cannot be copied into it",
        ));
    }
    let name = from
        .file_name()
        .ok_or_else(|| io::Error::other("a whole drive cannot be copied"))?;
    let dest = home.join(name);
    let shown = name.to_string_lossy().into_owned();
    if dest.exists() {
        return Ok((
            dest,
            format!("Opened the {shown} already in your main folder (not copied again)"),
        ));
    }
    // Copy under a temporary name so a failure cannot leave half a project.
    let partial = home.join(format!(".{shown}.partial"));
    let _ = fs::remove_dir_all(&partial);
    let mut count = 0;
    if let Err(e) = copy(&from, &partial, &mut count).and_then(|()| fs::rename(&partial, &dest)) {
        let _ = fs::remove_dir_all(&partial);
        return Err(e);
    }
    Ok((
        dest,
        format!("Copied {shown} into your main folder; the original is unchanged"),
    ))
}

fn copy(from: &Path, to: &Path, count: &mut u32) -> io::Result<()> {
    fs::create_dir(to)?;
    let cargo = from.join("Cargo.toml").exists();
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        // Links could loop forever; Cargo's build output is large and can be rebuilt.
        if kind.is_symlink() || (cargo && kind.is_dir() && entry.file_name() == "target") {
            continue;
        }
        *count += 1;
        if *count > LIMIT {
            return Err(io::Error::other("that folder is too large to copy"));
        }
        let dest = to.join(entry.file_name());
        if kind.is_dir() {
            copy(&entry.path(), &dest, count)?;
        } else {
            fs::copy(entry.path(), dest)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_once_without_build_output() {
        let root = std::env::temp_dir().join(format!("rustease-home-{}", std::process::id()));
        let (project, home) = (root.join("proj"), root.join("main"));
        fs::create_dir_all(project.join("target")).unwrap();
        fs::create_dir_all(project.join("src")).unwrap();
        fs::create_dir_all(&home).unwrap();
        fs::write(project.join("Cargo.toml"), "").unwrap();
        fs::write(project.join("src/a.rs"), "one").unwrap();

        let (dest, _) = import(&project, &home).unwrap();
        assert_eq!(fs::read_to_string(dest.join("src/a.rs")).unwrap(), "one");
        assert!(!dest.join("target").exists());

        fs::write(dest.join("src/a.rs"), "edited").unwrap();
        import(&project, &home).unwrap(); // must not overwrite the edit
        assert_eq!(fs::read_to_string(dest.join("src/a.rs")).unwrap(), "edited");

        assert!(import(&root, &home).is_err()); // contains the main folder
        fs::remove_dir_all(root).unwrap();
    }
}
