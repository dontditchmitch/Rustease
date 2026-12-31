//! The settings file, rustease.toml in the main folder.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::terminal::input::Key;
use crate::text::buffer::write_safely;
use crate::text::syntax::Kind;

pub const FILE: &str = "rustease.toml";

/// Written the first time. Every line is commented out, so that later versions
/// can change a default without being held back by this file.
pub const TEMPLATE: &str = r##"# Rustease settings. Remove the "#" in front of a line to change it, then
# save: the change applies at once. Delete this file to get a fresh copy.

[editor]
# tab_width = 4
# clock = 12                    # 12, 24 or off
# auto_complete = true          # suggestions while you type
# auto_pairs = true             # add the closing bracket or quote
# line_highlight = true
# vi_mode = false               # vi keys: normal, insert and visual modes

[build]
# c_compiler = "gcc"
# c_flags = "-Wall -Wextra -g"
# release = false               # optimised builds
# run_args = ""                 # passed to your program by F6
# shell = ""                    # for Ctrl+P; empty means sh, or cmd on Windows

[colors]
# Names (red, green, yellow, blue, magenta, cyan, white, gray, black, or
# bright_red and so on), a number from 0 to 255, or "#rrggbb".
# keyword = "magenta"
# type = "cyan"
# string = "green"
# number = "yellow"
# comment = "gray"
# preprocessor = "blue"
# line_background = 236
# selection_background = 24

[keys]
# ctrl+letter, ctrl+space, ctrl+/, f1 to f12, alt+up or alt+down.
# Give several separated by commas.
# save = "ctrl+s"
# quit = "ctrl+q"
# find = "ctrl+f"
# find_next = "ctrl+g"
# undo = "ctrl+z"
# redo = "ctrl+y"
# select_all = "ctrl+a"
# copy = "ctrl+c"
# cut = "ctrl+x"
# paste = "ctrl+v"
# comment = "ctrl+/"
# complete = "ctrl+space, ctrl+n"
# cursor_up = "alt+up"
# cursor_down = "alt+down"
# files = "ctrl+e, f2"
# build = "f5, ctrl+b"
# run = "f6, ctrl+r"
# shell = "ctrl+p, f7"
# last_output = "ctrl+o"
# next_error = "f8"
# library = "ctrl+k"
# tools = "f4"
# update = "ctrl+u"
# settings = "f9"
"##;

/// (name, default keys). The first default is what the editor acts on.
const ACTIONS: &[(&str, &str)] = &[
    ("save", "ctrl+s"),
    ("quit", "ctrl+q"),
    ("find", "ctrl+f"),
    ("find_next", "ctrl+g"),
    ("undo", "ctrl+z"),
    ("redo", "ctrl+y"),
    ("select_all", "ctrl+a"),
    ("copy", "ctrl+c"),
    ("cut", "ctrl+x"),
    ("paste", "ctrl+v"),
    ("comment", "ctrl+/"),
    ("complete", "ctrl+space, ctrl+n"),
    ("cursor_up", "alt+up"),
    ("cursor_down", "alt+down"),
    ("files", "ctrl+e, f2"),
    ("build", "f5, ctrl+b"),
    ("run", "f6, ctrl+r"),
    ("shell", "ctrl+p, f7"),
    ("last_output", "ctrl+o"),
    ("next_error", "f8"),
    ("library", "ctrl+k"),
    ("tools", "f4"),
    ("update", "ctrl+u"),
    ("settings", "f9"),
];

/// The setting a line is about, whether or not it is commented out.
fn setting(line: &str) -> Option<&str> {
    let (name, _) = line.trim().trim_start_matches(['#', ' ']).split_once('=')?;
    let name = name.trim();
    let plain = |c: char| c.is_ascii_lowercase() || c == '_';
    (!name.is_empty() && name.chars().all(plain)).then_some(name)
}

/// `text` with the template's settings that it lacks, or None if it has them
/// all. Nothing already there is changed.
fn add_missing(text: &str) -> Option<String> {
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<&str> = text.lines().collect();
    let header = |l: &str| l.trim().starts_with('[');
    let (mut section, mut previous, mut added) = ("", None, false);
    for wanted in TEMPLATE.lines() {
        if header(wanted) {
            (section, previous) = (wanted, None);
            continue;
        }
        let Some(name) = setting(wanted) else {
            continue;
        };
        let start = match lines.iter().position(|l| l.trim().starts_with(section)) {
            Some(i) => i,
            None => {
                lines.extend(["", section]);
                lines.len() - 1
            }
        };
        let end = lines[start + 1..]
            .iter()
            .position(|l| header(l))
            .map_or(lines.len(), |i| start + 1 + i);
        let found = lines[start + 1..end]
            .iter()
            .position(|l| setting(l) == Some(name));
        previous = Some(match found {
            Some(i) => start + 1 + i,
            None => {
                // After the setting that comes before it in the template.
                let at = previous.map_or(start + 1, |p| p + 1);
                lines.insert(at, wanted);
                added = true;
                at
            }
        });
    }
    added.then(|| lines.iter().map(|l| format!("{l}{eol}")).collect())
}

fn key(spec: &str) -> Option<Key> {
    let spec = spec.trim().to_ascii_lowercase();
    match spec.as_str() {
        "ctrl+space" => return Some(Key::Complete),
        "ctrl+/" => return Some(Key::Comment),
        "alt+up" => return Some(Key::AltUp),
        "alt+down" => return Some(Key::AltDown),
        _ => {}
    }
    if let Some(letter) = spec.strip_prefix("ctrl+") {
        let mut chars = letter.chars();
        let (c, None) = (chars.next()?, chars.next()) else {
            return None;
        };
        // Terminals send Ctrl+H, I, J and M as Backspace, Tab and Enter.
        return (c.is_ascii_lowercase() && !"hijm".contains(c)).then_some(Key::Ctrl(c));
    }
    let n: u8 = spec.strip_prefix('f')?.parse().ok()?;
    (1..=12).contains(&n).then_some(Key::F(n))
}

fn color(value: &str, background: bool) -> Option<String> {
    let base = if background { 48 } else { 38 };
    let value = value.trim().to_ascii_lowercase();
    if let Some(hex) = value.strip_prefix('#') {
        let n = u32::from_str_radix(hex, 16)
            .ok()
            .filter(|_| hex.len() == 6)?;
        return Some(format!(
            "\x1b[{base};2;{};{};{}m",
            n >> 16,
            n >> 8 & 255,
            n & 255
        ));
    }
    if let Ok(n) = value.parse::<u8>() {
        return Some(format!("\x1b[{base};5;{n}m"));
    }
    let (name, bright) = match value.strip_prefix("bright_") {
        Some(name) => (name, 8),
        None => (value.as_str(), 0),
    };
    let names = [
        "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
    ];
    let n = match names.iter().position(|&c| c == name) {
        Some(i) => i + bright,
        None if name == "gray" || name == "grey" => 8,
        None => return None,
    };
    Some(format!("\x1b[{base};5;{n}m"))
}

#[derive(Clone, PartialEq, Debug)]
pub struct Build {
    pub c_compiler: String,
    pub c_flags: Vec<String>,
    pub release: bool,
    pub run_args: Vec<String>,
    pub shell: String, // empty = the system's own
}

impl Default for Build {
    fn default() -> Self {
        let c_flags = ["-Wall", "-Wextra", "-g"].map(String::from).to_vec();
        Build {
            c_compiler: "gcc".into(),
            c_flags,
            release: false,
            run_args: Vec::new(),
            shell: String::new(),
        }
    }
}

pub struct Config {
    pub tab_width: usize,
    pub clock: u8, // 12, 24, or 0 for none
    pub auto_complete: bool,
    pub auto_pairs: bool,
    pub line_highlight: bool,
    pub vi_mode: bool,
    pub build: Build,
    colors: [String; 6],
    pub line_background: String,
    pub selection_background: String,
    keys: HashMap<String, Option<&'static str>>, // key -> action (None = freed up)
    pub problems: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Config::parse("")
    }
}

impl Config {
    pub fn path(home: &Path) -> PathBuf {
        home.join(FILE)
    }

    /// Create the file with the template if it is not there yet. A file from an
    /// older version gets the settings added since, commented out.
    pub fn create(home: &Path) -> io::Result<PathBuf> {
        let path = Config::path(home);
        if !path.exists() {
            fs::write(&path, TEMPLATE)?;
        } else if let Some(text) = fs::read_to_string(&path).ok().and_then(|t| add_missing(&t)) {
            // Not being able to add them is no reason to fail.
            let _ = write_safely(&path, text.as_bytes());
        }
        Ok(path)
    }

    pub fn load(home: &Path) -> Config {
        match fs::read_to_string(Config::path(home)) {
            Ok(text) => Config::parse(&text),
            Err(_) => Config::default(),
        }
    }

    /// Bad lines are reported in `problems` and otherwise ignored.
    pub fn parse(text: &str) -> Config {
        let mut c = Config {
            tab_width: 4,
            clock: 12,
            auto_complete: true,
            auto_pairs: true,
            line_highlight: true,
            vi_mode: false,
            build: Build::default(),
            // keyword, type, string, number, comment, preprocessor
            colors: [5, 6, 2, 3, 8, 4].map(|n| format!("\x1b[38;5;{n}m")),
            line_background: "\x1b[48;5;236m".into(),
            selection_background: "\x1b[48;5;24m".into(),
            keys: HashMap::new(),
            problems: Vec::new(),
        };
        let mut section = "";
        let mut chosen: Vec<(&'static str, String)> = Vec::new();
        for (number, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.split(']').next()) {
                section = name;
                continue;
            }
            let ok = line.split_once('=').is_some_and(|(name, value)| {
                let (name, value) = (name.trim(), value.trim());
                // Quotes allow "#"; otherwise "#" starts a comment.
                let value = match value.strip_prefix('"') {
                    Some(rest) => rest.split('"').next().unwrap_or(""),
                    None => value.split('#').next().unwrap_or("").trim(),
                };
                if section == "keys" {
                    let action = ACTIONS.iter().find(|a| a.0 == name);
                    let valid = value.split(',').all(|k| key(k).is_some());
                    if let (Some(action), true) = (action, valid) {
                        chosen.push((action.0, value.to_string()));
                        return true;
                    }
                    return false;
                }
                c.set(section, name, value).is_some()
            });
            if !ok {
                c.problems.push(format!("line {}: {line}", number + 1));
            }
        }
        c.bind(&chosen);
        c
    }

    fn set(&mut self, section: &str, name: &str, value: &str) -> Option<()> {
        let flag = || value.parse::<bool>().ok();
        let words = || value.split_whitespace().map(String::from).collect();
        match (section, name) {
            ("editor", "tab_width") => {
                self.tab_width = value.parse().ok().filter(|n| (1..=16).contains(n))?
            }
            ("editor", "clock") => {
                self.clock = match value {
                    "12" => 12,
                    "24" => 24,
                    "off" => 0,
                    _ => return None,
                }
            }
            ("editor", "auto_complete") => self.auto_complete = flag()?,
            ("editor", "auto_pairs") => self.auto_pairs = flag()?,
            ("editor", "line_highlight") => self.line_highlight = flag()?,
            ("editor", "vi_mode") => self.vi_mode = flag()?,
            ("build", "c_compiler") if !value.is_empty() => self.build.c_compiler = value.into(),
            ("build", "c_flags") => self.build.c_flags = words(),
            ("build", "release") => self.build.release = flag()?,
            ("build", "run_args") => self.build.run_args = words(),
            ("build", "shell") => self.build.shell = value.into(),
            ("colors", "line_background") => self.line_background = color(value, true)?,
            ("colors", "selection_background") => self.selection_background = color(value, true)?,
            ("colors", _) => {
                let i = [
                    "keyword",
                    "type",
                    "string",
                    "number",
                    "comment",
                    "preprocessor",
                ]
                .iter()
                .position(|&n| n == name)?;
                self.colors[i] = color(value, false)?;
            }
            _ => return None,
        }
        Some(())
    }

    fn bind(&mut self, chosen: &[(&'static str, String)]) {
        let id = |k: &Key| format!("{k:?}");
        // Defaults first, then the user's choices, which win.
        for &(action, keys) in ACTIONS {
            let replaced = chosen.iter().any(|c| c.0 == action);
            for k in keys.split(',').filter_map(key) {
                self.keys.insert(id(&k), (!replaced).then_some(action));
            }
        }
        let mut taken: Vec<String> = Vec::new();
        for (action, keys) in chosen {
            for k in keys.split(',').filter_map(key) {
                if taken.contains(&id(&k)) {
                    self.problems
                        .push(format!("a key is given to two actions ({action})"));
                }
                taken.push(id(&k));
                self.keys.insert(id(&k), Some(action));
            }
        }
        // Never leave the editor without a way out.
        if !self.keys.values().any(|a| *a == Some("quit")) {
            self.problems
                .push("quit had no key; ctrl+q still quits".into());
            self.keys.insert(id(&Key::Ctrl('q')), Some("quit"));
        }
    }

    /// Turn the key that was pressed into the one the editor acts on.
    /// None means the key has been unassigned.
    pub fn translate(&self, pressed: Key) -> Option<Key> {
        match self.keys.get(&format!("{pressed:?}")) {
            Some(Some(action)) => ACTIONS
                .iter()
                .find(|a| a.0 == *action)
                .and_then(|a| key(a.1.split(',').next()?)),
            Some(None) => None,
            None => Some(pressed),
        }
    }

    /// The escape sequence for a kind of text (starting from a plain style).
    pub fn color(&self, kind: Kind) -> String {
        let i = match kind {
            Kind::Normal => return "\x1b[0m".into(),
            Kind::Keyword => 0,
            Kind::Type => 1,
            Kind::Str => 2,
            Kind::Number => 3,
            Kind::Comment => 4,
            Kind::Preproc => 5,
        };
        format!("\x1b[0m{}", self.colors[i])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_is_all_defaults() {
        let uncommented: String = TEMPLATE
            .lines()
            .map(|l| match l.strip_prefix("# ") {
                Some(rest) if rest.contains(" = ") => format!("{rest}\n"),
                _ => format!("{l}\n"),
            })
            .collect();
        let c = Config::parse(&uncommented);
        assert_eq!(c.problems, Vec::<String>::new());
        assert_eq!(c.build, Build::default());
        assert_eq!(c.translate(Key::F(2)), Some(Key::Ctrl('e')));
    }

    #[test]
    fn older_files_get_new_settings() {
        assert_eq!(add_missing(TEMPLATE), None);
        let old = "# mine\r\n[editor]\r\ntab_width = 2\r\n# clock = 12\r\n\r\n[keys]\r\nsave = \"ctrl+w\"\r\n";
        let new = add_missing(old).unwrap();
        for kept in old.lines() {
            assert!(new.lines().any(|l| l == kept), "lost {kept}");
        }
        assert!(new.contains("# vi_mode = false"));
        assert!(new.contains("[build]\r\n# c_compiler"));
        assert!(
            !new.contains("# save = "),
            "a chosen key is not listed twice"
        );
        assert_eq!(add_missing(&new), None);
        let (before, after) = (Config::parse(old), Config::parse(&new));
        assert_eq!(after.problems, before.problems);
        assert_eq!(after.tab_width, 2);
        assert_eq!(after.translate(Key::Ctrl('w')), Some(Key::Ctrl('s')));
        // And the new line works once its "#" is removed.
        let on = new.replace("# vi_mode = false", "vi_mode = true");
        assert!(Config::parse(&on).vi_mode);
    }

    #[test]
    fn rebinding_keys_and_colors() {
        let c = Config::parse(
            "[keys]\nsave = \"ctrl+w\"\nbuild = f7\n[colors]\nkeyword = \"#ff8000\" # orange\n",
        );
        assert_eq!(c.translate(Key::Ctrl('w')), Some(Key::Ctrl('s')));
        assert_eq!(c.translate(Key::Ctrl('s')), None); // freed
        assert_eq!(c.translate(Key::F(7)), Some(Key::F(5)));
        assert_eq!(c.translate(Key::Char('a')), Some(Key::Char('a')));
        assert_eq!(c.color(Kind::Keyword), "\x1b[0m\x1b[38;2;255;128;0m");
        assert!(c.problems.is_empty());
    }

    #[test]
    fn mistakes_are_reported_and_quit_survives() {
        let c = Config::parse("[editor]\ntab_width = 99\n[keys]\nsave = ctrl+q\nfind = ctrl+m\n");
        assert_eq!(c.problems.len(), 3);
        assert_eq!(c.tab_width, 4);
        assert_eq!(c.translate(Key::Ctrl('q')), Some(Key::Ctrl('q')));
    }
}
