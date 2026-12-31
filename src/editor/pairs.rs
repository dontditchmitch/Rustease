//! Typing an opening bracket or quote adds the closing one.

use super::*;

fn closer(c: char) -> Option<char> {
    match c {
        '(' => Some(')'),
        '[' => Some(']'),
        '{' => Some('}'),
        '"' => Some('"'),
        '\'' => Some('\''),
        _ => None,
    }
}

impl Editor {
    /// Put a pair around the selection. False if `c` does not open a pair.
    pub(super) fn surround(&mut self, c: char) -> bool {
        let (Some((from, to)), Some(close)) = (self.selection(), closer(c)) else {
            return false;
        };
        let last = to.0 - from.0;
        let mut new = self.buf.lines[from.0..=to.0].to_vec();
        new[last].insert(to.1, close); // the end first, so `from.1` stays right
        new[0].insert(from.1, c);
        let inner = (from.0, from.1 + 1);
        let end = (to.0, to.1 + (last == 0) as usize);
        self.buf.replace(from.0, last + 1, new, self.cur, end);
        // Keep the same text selected, so pairs can be stacked.
        self.set_cursor(end);
        self.anchor = Some(inner);
        true
    }

    /// An ordinary typed character.
    pub(super) fn type_char(&mut self, c: char) {
        let (row, col) = self.cur;
        let line = &self.buf.lines[row];
        let next = line.get(col).copied();
        let prev = col.checked_sub(1).map(|i| line[i]);

        // Typing the closer that is already there just steps over it.
        if next == Some(c) && matches!(c, ')' | ']' | '}' | '"' | '\'') && prev != Some('\\') {
            return self.set_cursor((row, col + 1));
        }

        // Only pair when nothing is about to be wrapped by accident.
        let room = next.is_none_or(|n| n.is_whitespace() || ")]},;:.".contains(n));
        let wanted = match c {
            '(' | '[' | '{' => room,
            // Not after a letter (don't), an escape, or a quote.
            '"' => {
                room && self.lang != Lang::Plain
                    && !prev.is_some_and(|p| is_word(p) || p == '\\' || p == '"')
            }
            // In Rust a single quote is usually a lifetime.
            '\'' => {
                room && matches!(self.lang, Lang::C | Lang::Shell)
                    && !prev.is_some_and(|p| is_word(p) || p == '\\' || p == '\'')
            }
            _ => false,
        };
        let text: String = match closer(c).filter(|_| wanted && self.config.auto_pairs) {
            Some(close) => [c, close].iter().collect(),
            None => c.to_string(),
        };
        self.buf.insert(self.cur, &text);
        self.set_cursor((row, col + 1));
    }

    /// Backspace between an empty pair removes both halves.
    pub(super) fn delete_pair(&mut self) -> bool {
        let (row, col) = self.cur;
        let line = &self.buf.lines[row];
        if col == 0 || col >= line.len() || closer(line[col - 1]) != Some(line[col]) {
            return false;
        }
        self.buf.delete((row, col - 1), (row, col + 1), self.cur);
        self.set_cursor((row, col - 1));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(keys: &str) -> (String, usize) {
        let mut e = Editor::blank(std::env::temp_dir(), false);
        e.path = "t.rs".into();
        e.lang = Lang::Rust;
        for c in keys.chars() {
            e.handle(if c == '<' {
                Key::Backspace
            } else {
                Key::Char(c)
            });
        }
        (e.buf.text(), e.cur.1)
    }

    #[test]
    fn pairs() {
        assert_eq!(typed("f("), ("f()".into(), 2));
        assert_eq!(typed("f()"), ("f()".into(), 3));
        assert_eq!(typed("{[<"), ("{}".into(), 1));
        assert_eq!(typed("(\"hi\")"), ("(\"hi\")".into(), 6));
        assert_eq!(typed("&'a"), ("&'a".into(), 3));
    }

    #[test]
    fn wraps_selection() {
        let mut e = Editor::blank(std::env::temp_dir(), false);
        e.path = "t.rs".into();
        e.buf = Buffer::from_text("ab");
        e.handle(Key::Ctrl('a'));
        e.handle(Key::Char('('));
        e.handle(Key::Char('['));
        assert_eq!(e.buf.text(), "([ab])");
    }
}
