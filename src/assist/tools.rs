//! Finding language servers, and downloading rust-analyzer if it is missing.

use std::env::consts::{ARCH, EXE_SUFFIX};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const RELEASES: &str = "https://github.com/rust-lang/rust-analyzer/releases/latest/download";

fn home() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

/// Where Rustease keeps programs it downloads.
fn own_dir() -> Option<PathBuf> {
    home().map(|h| h.join(".rustease").join("bin"))
}

/// The program exists and starts. (A rustup stand-in for a missing part fails.)
fn works(program: &Path) -> bool {
    Command::new(program)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Places a program might be, most preferred first.
fn candidates(name: &str) -> Vec<PathBuf> {
    let file = format!("{name}{EXE_SUFFIX}");
    let mut list = Vec::new();
    if name == "rust-analyzer" {
        list.extend(std::env::var_os("RUSTEASE_RUST_ANALYZER").map(PathBuf::from));
    }
    if let Some(path) = std::env::var_os("PATH") {
        list.extend(std::env::split_paths(&path).map(|d| d.join(&file)));
    }
    if name == "rust-analyzer" {
        if let Ok(out) = Command::new("rustup")
            .args(["which", name])
            .stderr(Stdio::null())
            .output()
        {
            list.push(PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()));
        }
        list.extend(own_dir().map(|d| d.join(&file)));
        // The copy that comes with the VS Code extension, newest first.
        for editor in [".vscode", ".vscode-server"] {
            let Some(dir) = home().map(|h| h.join(editor).join("extensions")) else {
                continue;
            };
            let mut found: Vec<PathBuf> = fs::read_dir(dir)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| {
                    e.file_name()
                        .to_string_lossy()
                        .starts_with("rust-lang.rust-analyzer-")
                })
                .map(|e| e.path().join("server").join(&file))
                .collect();
            found.sort();
            list.extend(found.into_iter().rev());
        }
    }
    if name == "clangd" && cfg!(windows) {
        for dir in [
            r"C:\msys64\ucrt64\bin",
            r"C:\msys64\mingw64\bin",
            r"C:\msys64\clang64\bin",
            r"C:\Program Files\LLVM\bin",
        ] {
            list.push(Path::new(dir).join(&file));
        }
    }
    list
}

pub fn find(name: &str) -> Option<PathBuf> {
    candidates(name)
        .into_iter()
        .find(|p| p.is_file() && works(p))
}

/// Get rust-analyzer: through rustup if possible, otherwise from its releases.
pub fn install_rust_analyzer() -> Result<PathBuf, String> {
    // Needed for suggestions from the standard library. Failure is not fatal.
    let _ = Command::new("rustup")
        .args(["component", "add", "rust-src"])
        .stdin(Stdio::null())
        .output();
    let added = Command::new("rustup")
        .args(["component", "add", "rust-analyzer"])
        .stdin(Stdio::null())
        .output()
        .is_ok_and(|o| o.status.success());
    if added {
        if let Some(path) = find("rust-analyzer") {
            return Ok(path);
        }
    }
    download().map_err(|e| format!("could not download rust-analyzer: {e}"))
}

fn run(command: &mut Command) -> Result<(), String> {
    let out = command
        .stdin(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

fn download() -> Result<PathBuf, String> {
    let io = |e: std::io::Error| e.to_string();
    let dir = own_dir().ok_or("no user folder")?;
    fs::create_dir_all(&dir).map_err(io)?;
    let (target, kind) = if cfg!(windows) {
        ("pc-windows-msvc", "zip")
    } else {
        ("unknown-linux-gnu", "gz")
    };
    let name = format!("rust-analyzer-{ARCH}-{target}.{kind}");
    // Unpack somewhere private first, so a broken download is never left in use.
    let temp = dir.join(format!("download-{}", std::process::id()));
    fs::create_dir_all(&temp).map_err(io)?;
    let result = (|| {
        let archive = temp.join(&name);
        run(Command::new("curl")
            .args([
                "--fail",
                "--silent",
                "--show-error",
                "--location",
                "--proto",
                "=https",
                "--max-time",
                "600",
                "--output",
            ])
            .arg(&archive)
            .arg(format!("{RELEASES}/{name}")))?;
        let file = format!("rust-analyzer{EXE_SUFFIX}");
        let unpacked = temp.join(&file);
        if cfg!(windows) {
            // Windows' own tar reads zip files; other "tar" programs may not.
            let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
            let tar = PathBuf::from(root).join("System32").join("tar.exe");
            run(Command::new(tar)
                .arg("-xf")
                .arg(&archive)
                .arg("-C")
                .arg(&temp)
                .arg(&file))?;
        } else {
            let out = fs::File::create(&unpacked).map_err(io)?;
            let status = Command::new("gzip")
                .arg("-dc")
                .arg(&archive)
                .stdout(out)
                .stderr(Stdio::null())
                .status()
                .map_err(io)?;
            if !status.success() {
                return Err("could not unpack it".into());
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&unpacked, fs::Permissions::from_mode(0o755)).map_err(io)?;
            }
        }
        if !works(&unpacked) {
            return Err("the downloaded program does not run here".into());
        }
        let place = dir.join(&file);
        fs::rename(&unpacked, &place).map_err(io)?;
        Ok(place)
    })();
    let _ = fs::remove_dir_all(&temp);
    result
}

/// What `rustease --tools` prints.
pub fn report() -> String {
    ["rust-analyzer", "clangd", "cargo", "rustc", "gcc", "curl"]
        .map(|name| match find(name) {
            Some(path) => format!("{name:<14} {}", path.display()),
            None => format!("{name:<14} not found"),
        })
        .join("\n")
}
