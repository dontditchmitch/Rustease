//! Small hand-written highlighter for Rust and C.

use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Lang {
    Rust,
    C,
    Shell,
    Plain,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Normal,
    Keyword,
    Type,
    Str,
    Number,
    Comment,
    Preproc,
}

/// What is still "open" when a line ends.
#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub enum State {
    #[default]
    Code,
    Comment(u32), // nesting depth (Rust block comments nest)
    Str(u32),     // Rust strings span lines; the number is the count of '#'s, MAX = not raw
}

const RUST_KW: &str = "as async await break const continue crate dyn else enum extern false fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait true type unsafe use where while";
const RUST_TY: &str = "bool char f32 f64 i8 i16 i32 i64 i128 isize str u8 u16 u32 u64 u128 usize String Vec Option Result Box";
const C_KW: &str = "auto break case continue default do else enum extern for goto if inline register restrict return sizeof static struct switch typedef union volatile while const";
const C_TY: &str = "bool char double float int long short signed unsigned void size_t ssize_t int8_t int16_t int32_t int64_t uint8_t uint16_t uint32_t uint64_t FILE";

const SH_KW: &str = "if then else elif fi for while until do done case esac in function select return exit break continue";
const SH_TY: &str =
    "cd echo eval exec export local printf read readonly set shift source test trap unset";

pub fn keywords(lang: Lang) -> impl Iterator<Item = &'static str> {
    let (kw, ty) = match lang {
        Lang::Rust => (RUST_KW, RUST_TY),
        Lang::C => (C_KW, C_TY),
        Lang::Shell => (SH_KW, SH_TY),
        Lang::Plain => ("", ""),
    };
    kw.split_whitespace().chain(ty.split_whitespace())
}

pub fn detect(path: &Path) -> Lang {
    match path.extension().and_then(|e| e.to_str()) {
        Some("rs") => Lang::Rust,
        Some("c" | "h") => Lang::C,
        Some("sh" | "bash") => Lang::Shell,
        _ => Lang::Plain,
    }
}

pub fn highlight(lang: Lang, line: &[char], mut state: State) -> (Vec<Kind>, State) {
    let n = line.len();
    let mut out = vec![Kind::Normal; n];
    if lang == Lang::Plain {
        return (out, state);
    }
    if lang == Lang::Shell {
        shell(line, &mut out);
        return (out, state);
    }
    let at = |i: usize| line.get(i).copied().unwrap_or('\0');
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    let mut i = 0;

    if lang == Lang::C
        && state == State::Code
        && line.iter().find(|c| !c.is_whitespace()) == Some(&'#')
    {
        out.fill(Kind::Preproc);
        // Keep scanning so a comment opened on this line is still tracked.
    }
    let preproc = out.first() == Some(&Kind::Preproc);

    while i < n {
        match state {
            State::Comment(depth) => {
                out[i] = Kind::Comment;
                if at(i) == '*' && at(i + 1) == '/' {
                    out[i + 1] = Kind::Comment;
                    state = if depth > 1 {
                        State::Comment(depth - 1)
                    } else {
                        State::Code
                    };
                    i += 2;
                } else if lang == Lang::Rust && at(i) == '/' && at(i + 1) == '*' {
                    out[i + 1] = Kind::Comment;
                    state = State::Comment(depth + 1);
                    i += 2;
                } else {
                    i += 1;
                }
            }
            State::Str(hashes) => {
                out[i] = Kind::Str;
                if hashes == u32::MAX && at(i) == '\\' {
                    if i + 1 < n {
                        out[i + 1] = Kind::Str;
                    }
                    i += 2;
                    continue;
                }
                let raw = if hashes == u32::MAX {
                    0
                } else {
                    hashes as usize
                };
                if at(i) == '"' && (1..=raw).all(|k| at(i + k) == '#') {
                    for k in 1..=raw {
                        out[i + k] = Kind::Str;
                    }
                    i += raw;
                    state = State::Code;
                }
                i += 1;
            }
            State::Code => {
                let c = at(i);
                if c == '/' && at(i + 1) == '/' {
                    out[i..].fill(Kind::Comment);
                    break;
                } else if c == '/' && at(i + 1) == '*' {
                    out[i] = Kind::Comment;
                    out[i + 1] = Kind::Comment;
                    state = State::Comment(1);
                    i += 2;
                } else if c == '"' {
                    out[i] = Kind::Str;
                    // Look back for r, r#, br##, ...
                    let mut k = i;
                    while k > 0 && at(k - 1) == '#' {
                        k -= 1;
                    }
                    let raw = lang == Lang::Rust && k > 0 && at(k - 1) == 'r';
                    state = State::Str(if raw { (i - k) as u32 } else { u32::MAX });
                    i += 1;
                } else if c == '\'' {
                    // A char literal, or else a Rust lifetime (left uncoloured).
                    let end = if at(i + 1) == '\\' {
                        (i + 3..n).find(|&j| at(j) == '\'')
                    } else if at(i + 2) == '\'' {
                        Some(i + 2)
                    } else {
                        None
                    };
                    match end {
                        Some(e) => {
                            out[i..=e].fill(Kind::Str);
                            i = e + 1;
                        }
                        None => i += 1,
                    }
                } else if ident(c) {
                    let start = i;
                    while i < n
                        && (ident(at(i))
                            || (c.is_ascii_digit() && at(i) == '.' && at(i + 1).is_ascii_digit()))
                    {
                        i += 1;
                    }
                    let word: String = line[start..i].iter().collect();
                    let (kw, ty) = if lang == Lang::Rust {
                        (RUST_KW, RUST_TY)
                    } else {
                        (C_KW, C_TY)
                    };
                    let kind = if c.is_ascii_digit() {
                        Kind::Number
                    } else if preproc {
                        Kind::Preproc
                    } else if kw.split(' ').any(|w| w == word) {
                        Kind::Keyword
                    } else if ty.split(' ').any(|w| w == word) {
                        Kind::Type
                    } else {
                        Kind::Normal
                    };
                    out[start..i].fill(kind);
                } else {
                    i += 1;
                }
            }
        }
    }
    // Ordinary C strings cannot run onto the next line without a backslash.
    if lang == Lang::C && matches!(state, State::Str(_)) && line.last() != Some(&'\\') {
        state = State::Code;
    }
    (out, state)
}

/// Shell scripts: comments, quotes, variables and keywords, a line at a time.
fn shell(line: &[char], out: &mut [Kind]) {
    let part = |c: char| c.is_alphanumeric() || c == '_';
    let mut i = 0;
    while i < line.len() {
        let c = line[i];
        let start = i;
        i += 1;
        let kind = if c == '#' && (start == 0 || line[start - 1].is_whitespace()) {
            i = line.len();
            Kind::Comment
        } else if c == '"' || c == '\'' {
            while i < line.len() && line[i] != c {
                i += if c == '"' && line[i] == '\\' { 2 } else { 1 };
            }
            i = (i + 1).min(line.len());
            Kind::Str
        } else if c == '$' {
            while i < line.len() && (part(line[i]) || "{}?#@*".contains(line[i])) {
                i += 1;
            }
            Kind::Type
        } else if part(c) {
            while i < line.len() && part(line[i]) {
                i += 1;
            }
            let word: String = line[start..i].iter().collect();
            if c.is_ascii_digit() {
                Kind::Number
            } else if SH_KW.split(' ').any(|w| w == word) {
                Kind::Keyword
            } else if SH_TY.split(' ').any(|w| w == word) {
                Kind::Type
            } else {
                Kind::Normal
            }
        } else {
            Kind::Normal
        };
        out[start..i].fill(kind);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(lang: Lang, s: &str, st: State) -> (Vec<Kind>, State) {
        highlight(lang, &s.chars().collect::<Vec<_>>(), st)
    }

    #[test]
    fn states_carry_across_lines() {
        assert_eq!(
            run(Lang::C, "int x; /* a", State::Code).1,
            State::Comment(1)
        );
        assert_eq!(
            run(Lang::C, "b */ return", State::Comment(1)).1,
            State::Code
        );
        assert_eq!(run(Lang::Rust, "r#\"a \" b", State::Code).1, State::Str(1));
        assert_eq!(run(Lang::Rust, "\"# ;", State::Str(1)).1, State::Code);
        assert_eq!(
            run(Lang::Rust, "fn f<'a>()", State::Code).0[0],
            Kind::Keyword
        );
        assert_eq!(
            run(Lang::Rust, "\"ends\\", State::Code).1,
            State::Str(u32::MAX)
        );
    }
}
