//! Turns raw terminal input into key presses.

/// A mouse report. `x` and `y` count from 0 at the top left.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mouse {
    pub button: u16, // 0 left, 32 left drag, 64 wheel up, 65 wheel down
    pub x: usize,
    pub y: usize,
    pub down: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Key {
    Mouse(Mouse),
    Shift(Box<Key>), // Shift held with a movement key
    AltUp,
    AltDown,
    BackTab,
    Comment,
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
    F(u8),
    Complete,
}

#[derive(Default)]
pub struct Parser {
    paste: Option<String>, // Some while inside a bracketed paste
    partial: String,       // the start of a sequence cut off at the end of a read
}

const PASTE_END: &str = "\x1b[201~";

impl Parser {
    pub fn feed(&mut self, input: &str) -> Vec<Key> {
        let joined = std::mem::take(&mut self.partial) + input;
        let mut s = joined.as_str();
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
            let Some(c) = s.chars().next() else {
                return keys;
            };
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
                            // A numbered or mouse sequence split between two reads.
                            None if s.len() > 1
                                && s.starts_with('[')
                                && s[1..].bytes().all(|b| b"<;0123456789".contains(&b)) =>
                            {
                                self.partial = format!("\x1b{s}");
                                return keys;
                            }
                            None => Key::Esc,
                        }
                    } else {
                        Key::Esc
                    }
                }
                '\r' | '\n' => Key::Enter,
                '\t' => Key::Tab,
                '\x1f' => Key::Comment, // Ctrl+/
                '\0' => Key::Complete,  // Ctrl+Space
                '\x7f' | '\x08' => Key::Backspace,
                c if (c as u32) < 32 => Key::Ctrl((c as u8 + b'a' - 1) as char),
                c => Key::Char(c),
            };
            keys.push(key);
        }
    }
}

/// SGR mouse report: "<button;column;row" ending in M (press) or m (release).
fn mouse(seq: &str) -> Option<Key> {
    let down = seq.ends_with('M');
    let mut n = seq[1..seq.len() - 1]
        .split(';')
        .map(|p| p.parse::<u16>().ok());
    let (button, x, y) = (n.next()??, n.next()??, n.next()??);
    Some(Key::Mouse(Mouse {
        button,
        x: x.saturating_sub(1) as usize,
        y: y.saturating_sub(1) as usize,
        down,
    }))
}

/// Keys with a modifier arrive as "1;2A" or "5;2~" (2 = Shift, 3 = Alt).
fn modified(seq: &str) -> Option<Key> {
    let (number, rest) = seq.split_once(';')?;
    let end = rest.chars().last()?;
    let modifier = &rest[..rest.len() - 1];
    let plain = if end == '~' {
        decode(&format!("{number}~"))?
    } else {
        decode(&end.to_string())?
    };
    Some(match (modifier, plain) {
        ("3" | "7", Key::Up) => Key::AltUp,
        ("3" | "7", Key::Down) => Key::AltDown,
        ("2" | "6", k) => Key::Shift(Box::new(k)),
        (_, k) => k,
    })
}

fn decode(seq: &str) -> Option<Key> {
    if seq.starts_with('<') {
        return mouse(seq);
    }
    if seq.contains(';') {
        return modified(seq);
    }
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
        "P" | "11~" => Key::F(1),
        "Q" | "12~" => Key::F(2),
        "R" | "13~" => Key::F(3),
        "S" | "14~" => Key::F(4),
        "15~" => Key::F(5),
        "17~" => Key::F(6),
        "18~" => Key::F(7),
        "19~" => Key::F(8),
        "20~" => Key::F(9),
        "21~" => Key::F(10),
        "23~" => Key::F(11),
        "24~" => Key::F(12),
        "Z" => Key::BackTab,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mouse_and_modifiers() {
        let mut p = Parser::default();
        assert_eq!(
            p.feed("\x1b[1;2B\x1b[1;3A\x1b[<0;5"),
            vec![Key::Shift(Box::new(Key::Down)), Key::AltUp]
        );
        assert_eq!(
            p.feed(";3M"),
            vec![Key::Mouse(Mouse {
                button: 0,
                x: 4,
                y: 2,
                down: true
            })]
        );
    }

    #[test]
    fn keys_and_split_paste() {
        let mut p = Parser::default();
        assert_eq!(
            p.feed("a\x1b[A\x13"),
            vec![Key::Char('a'), Key::Up, Key::Ctrl('s')]
        );
        assert_eq!(p.feed("\x1b[200~x\r"), vec![]);
        assert_eq!(
            p.feed("y\x1b[201~z"),
            vec![Key::Paste("x\ry".into()), Key::Char('z')]
        );
    }
}
