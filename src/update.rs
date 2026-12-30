//! Checks GitHub Releases for a newer version and installs it.
//! Downloads use `curl`, which comes with Windows 10+ and most Linux systems.

use std::env::consts::{EXE_SUFFIX, OS};
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::mpsc::{self, Receiver};

use crate::assist::json::{self, Value};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

const LATEST: &str = "https://api.github.com/repos/dontditchmitch/Rustease/releases/latest";
const DOWNLOADS: &str = "https://github.com/dontditchmitch/rustease/releases/download/";

#[derive(Debug, PartialEq)]
pub struct Release {
    pub version: String,
    url: String,
}

fn numbers(version: &str) -> Option<(u64, u64, u64)> {
    let mut parts = version
        .strip_prefix('v')
        .unwrap_or(version)
        .split('.')
        .map(|p| p.parse().ok());
    Some((parts.next()??, parts.next()??, parts.next()??))
}

/// The release described by GitHub's reply, if it is newer than this program.
fn newer(reply: &str, current: &str) -> Result<Option<Release>, String> {
    let v = json::parse(reply).ok_or("could not read GitHub's reply")?;
    let tag = v
        .get("tag_name")
        .and_then(Value::str)
        .ok_or("no release found")?;
    let (new, now) = (
        numbers(tag).ok_or("unexpected version tag")?,
        numbers(current).ok_or("bad version")?,
    );
    if new <= now {
        return Ok(None);
    }
    let wanted = format!("rustease-{OS}-{}{EXE_SUFFIX}", std::env::consts::ARCH);
    let url = v
        .get("assets")
        .and_then(Value::arr)
        .into_iter()
        .flatten()
        .find(|a| a.get("name").and_then(Value::str) == Some(&wanted))
        .and_then(|a| a.get("browser_download_url"))
        .and_then(Value::str)
        .ok_or(format!("{tag} has no download for this system yet"))?;
    // Only ever download from this project's own release page.
    if !url.to_ascii_lowercase().starts_with(DOWNLOADS) {
        return Err("unexpected download address".into());
    }
    Ok(Some(Release {
        version: format!("{}.{}.{}", new.0, new.1, new.2),
        url: url.to_string(),
    }))
}

fn curl(args: &[&str]) -> Result<Vec<u8>, String> {
    let out = Command::new("curl")
        .args([
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--proto",
            "=https",
            "--user-agent",
            "rustease",
        ])
        .args(args)
        .output()
        .map_err(|e| format!("could not run curl: {e}"))?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

pub fn check() -> Result<Option<Release>, String> {
    let reply = curl(&["--max-time", "10", LATEST]).map_err(|e| {
        if e.contains("404") {
            "no release has been published yet".into()
        } else {
            e
        }
    })?;
    newer(&String::from_utf8_lossy(&reply), VERSION)
}

/// Check without holding up the editor. Failures are silent.
pub fn check_in_background() -> Receiver<Release> {
    let (tx, rx) = mpsc::channel();
    if std::env::var_os("RUSTEASE_NO_UPDATE_CHECK").is_none() {
        std::thread::spawn(move || {
            if let Ok(Some(release)) = check() {
                let _ = tx.send(release);
            }
        });
    }
    rx
}

/// Download the release and put it where this program is.
pub fn install(release: &Release) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let new = exe.with_file_name(format!("rustease-new{EXE_SUFFIX}"));
    let result = download(release, &new).and_then(|()| swap(&exe, &new));
    let _ = fs::remove_file(&new); // already moved away if everything worked
    result
}

fn download(release: &Release, to: &Path) -> Result<(), String> {
    let path = to
        .to_str()
        .ok_or("the program folder has an unusual name")?;
    curl(&["--max-time", "120", "--output", path, &release.url])?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(to, fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    }
    // Make sure the download runs and is the version we expect.
    let out = Command::new(to)
        .arg("--version")
        .output()
        .map_err(|e| format!("the download does not run: {e}"))?;
    if String::from_utf8_lossy(&out.stdout).trim() != format!("rustease {}", release.version) {
        return Err("the download is not the expected version".into());
    }
    Ok(())
}

fn old_copy(exe: &Path) -> std::path::PathBuf {
    exe.with_file_name(format!("rustease-old{EXE_SUFFIX}"))
}

fn swap(exe: &Path, new: &Path) -> Result<(), String> {
    let fail = |e: std::io::Error| format!("could not replace {}: {e}", exe.display());
    if cfg!(windows) {
        // Windows will not overwrite a running program, but it can be renamed.
        let old = old_copy(exe);
        let _ = fs::remove_file(&old);
        fs::rename(exe, &old).map_err(fail)?;
        fs::rename(new, exe).map_err(|e| {
            let _ = fs::rename(&old, exe);
            fail(e)
        })
    } else {
        fs::rename(new, exe).map_err(fail)
    }
}

/// Remove the previous version left behind by an update on Windows.
pub fn clean_up() {
    if let Ok(exe) = std::env::current_exe() {
        if cfg!(windows) {
            let _ = fs::remove_file(old_copy(&exe));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(tag: &str, url: &str) -> String {
        let name = format!("rustease-{OS}-{}{EXE_SUFFIX}", std::env::consts::ARCH);
        format!(
            r#"{{"tag_name":"{tag}","assets":[{{"name":"{name}","browser_download_url":"{url}"}}]}}"#
        )
    }

    #[test]
    fn only_newer_releases_from_this_project() {
        let good = "https://github.com/dontditchmitch/Rustease/releases/download/v0.10.0/x";
        assert_eq!(
            newer(&reply("v0.10.0", good), "0.9.1")
                .unwrap()
                .unwrap()
                .version,
            "0.10.0"
        );
        assert_eq!(newer(&reply("v0.1.0", good), "0.1.0"), Ok(None));
        assert!(newer(&reply("v9.0.0", "https://example.com/x"), "0.1.0").is_err());
        assert!(newer(r#"{"message":"Not Found"}"#, "0.1.0").is_err());
    }
}
