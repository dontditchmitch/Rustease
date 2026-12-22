//! Turns raw terminal input into key presses.

#[derive(Debug, PartialEq)]
pub enum Key {
    Char(char),
    Ctrl(char),
    Paste(String),
    Enter,
    Tab,
    Backspace,
    Delete,
    Esc,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    F2,
    F5,
    F6,
    Complete,
}

#[derive(Default)]
pub struct Parser {
    paste: Option<String>, // Some while inside a bracketed paste
}

const PASTE_END: &str = "\x1b[201~";

impl Parser {
    pub fn feed(&mut self, mut s: &str) -> Vec<Key> {
        let mut keys = Vec::new();
        loop {
            if let Some(mut p) = self.paste.take() {
                p.push_str(s);
                match p.find(PASTE_END) {
                    Some(end) => {
                        let rest = p[end + PASTE_END.len()..].to_string();
                        p.truncate(end);
                        keys.push(Key::Paste(p));
                        keys.extend(self.feed(&rest));
                    }
                    None => self.paste = Some(p),
                }
                return keys;
            }
            let Some(c) = s.chars().next() else { return keys };
            s = &s[c.len_utf8()..];
            let key = match c {
                '\x1b' => {
                    if let Some(rest) = s.strip_prefix("[200~") {
                        self.paste = Some(String::new());
                        s = rest;
                        continue;
                    }
                    if s.starts_with('[') || s.starts_with('O') {
                        // Sequence ends at the first letter or '~' after the prefix.
                        let body = &s[1..];
                        match body.find(|c: char| c.is_ascii_alphabetic() || c == '~') {
                            Some(end) => {
                                let seq = &body[..=end];
                                s = &body[end + 1..];
                                match decode(seq) {
                                    Some(k) => k,
                                    None => continue,
                                }
                            }
                            None => Key::Esc,
                        }
                    } else {
                        Key::Esc
                    }
                }
                '\r' | '\n' => Key::Enter,
                '\t' => Key::Tab,
                '\0' | '\x0e' => Key::Complete, // Ctrl+Space or Ctrl+N
                '\x7f' | '\x08' => Key::Backspace,
                c if (c as u32) < 32 => Key::Ctrl((c as u8 + b'a' - 1) as char),
                c => Key::Char(c),
            };
            keys.push(key);
        }
    }
}

fn decode(seq: &str) -> Option<Key> {
    Some(match seq {
        "A" => Key::Up,
        "B" => Key::Down,
        "C" => Key::Right,
        "D" => Key::Left,
        "H" | "1~" | "7~" => Key::Home,
        "F" | "4~" | "8~" => Key::End,
        "3~" => Key::Delete,
        "5~" => Key::PageUp,
        "6~" => Key::PageDown,
        "Q" | "12~" => Key::F2,
        "15~" => Key::F5,
        "17~" => Key::F6,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_split_paste() {
        let mut p = Parser::default();
        assert_eq!(p.feed("a\x1b[A\x13"), vec![Key::Char('a'), Key::Up, Key::Ctrl('s')]);
        assert_eq!(p.feed("\x1b[200~x\r"), vec![]);
        assert_eq!(p.feed("y\x1b[201~z"), vec![Key::Paste("x\ry".into()), Key::Char('z')]);
    }
}
