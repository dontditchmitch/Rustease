//! Vi mode: normal, insert and visual modes, and the ":" line.
//! Off unless the settings file says vi_mode = true.

use super::*;

#[derive(Default, Clone, Copy, PartialEq, Debug)]
pub(super) enum Mode {
    #[default]
    Normal,
    Insert,
    Visual,
    Lines, // visual, whole lines
}

#[derive(Default)]
pub(super) struct Vi {
    pub mode: Mode,
    keys: String,                // a command typed so far, such as "2d"
    pub command: Option<String>, // Some while the ":" line is open
    find: Option<(char, char)>,  // the last f, F, t or T, for ; and ,
    record: Vec<Key>,            // keys of the change being made
    before: u64,                 // edit count when that change began
    last: Vec<Key>,              // the last change, for "."
    forget: bool,                // this change is not one "." can repeat
    pub replaying: bool,
}

/// A parsed normal or visual command.
#[derive(PartialEq, Debug)]
struct Parsed {
    count: Option<usize>,
    operator: Option<char>,
    name: char, // the motion or command
    arg: Option<char>,
}

#[derive(PartialEq, Debug)]
enum Parse {
    More,
    Bad,
    Done(Parsed),
}

fn parse(keys: &str, visual: bool) -> Parse {
    let mut chars = keys.chars().peekable();
    let number = |chars: &mut std::iter::Peekable<std::str::Chars>| {
        let mut n: Option<usize> = None;
        while let Some(&c) = chars.peek() {
            let Some(d) = c.to_digit(10) else { break };
            if d == 0 && n.is_none() {
                break; // a leading 0 is the "start of line" motion
            }
            n = Some((n.unwrap_or(0) * 10 + d as usize).min(100_000));
            chars.next();
        }
        n
    };
    let first = number(&mut chars);
    let Some(mut name) = chars.next() else {
        return Parse::More;
    };
    let mut operator = None;
    let mut count = first;
    if !visual && "dcy<>".contains(name) {
        operator = Some(name);
        let second = number(&mut chars);
        if second.is_some() {
            count = Some(first.unwrap_or(1) * second.unwrap_or(1));
        }
        let Some(next) = chars.next() else {
            return Parse::More;
        };
        name = next;
    }
    // Some keys need one more character.
    let object = (name == 'i' || name == 'a') && (operator.is_some() || visual);
    let mut arg = None;
    if object || "fFtTrgZ".contains(name) {
        let Some(c) = chars.next() else {
            return Parse::More;
        };
        arg = Some(c);
    }
    let motion = "hjklwWbBeE0^$G%{}fFtT;,".contains(name) || (name == 'g' && arg == Some('g'));
    let known = match operator {
        Some(op) => motion || object || name == op,
        None if visual => motion || object || "dxcsy<>~pJoUuvV:IA([\"'".contains(name),
        None => motion || "iaIAoOxXsSDCYrJ~pPu.vVnN*/:Z".contains(name),
    };
    if !known {
        return Parse::Bad;
    }
    Parse::Done(Parsed {
        count,
        operator,
        name,
        arg,
    })
}

#[derive(PartialEq)]
enum Span {
    Exclusive,
    Inclusive,
    Whole, // whole lines
}

/// 0 blank, 1 letters and digits, 2 punctuation. An empty line is a word of
/// its own (3), as in vi.
fn class(lines: &[Vec<char>], (row, col): Pos, big: bool) -> u8 {
    match lines[row].get(col) {
        None if lines[row].is_empty() => 3,
        None => 0,
        Some(c) if c.is_whitespace() => 0,
        Some(&c) if big || is_word(c) => 1,
        Some(_) => 2,
    }
}

fn next(lines: &[Vec<char>], (row, col): Pos) -> Option<Pos> {
    if col < lines[row].len() {
        Some((row, col + 1))
    } else if row + 1 < lines.len() {
        Some((row + 1, 0))
    } else {
        None
    }
}

fn prev(lines: &[Vec<char>], (row, col): Pos) -> Option<Pos> {
    if col > 0 {
        Some((row, col - 1))
    } else if row > 0 {
        Some((row - 1, lines[row - 1].len()))
    } else {
        None
    }
}

/// The start of the next word.
fn word_forward(lines: &[Vec<char>], mut p: Pos, big: bool) -> Pos {
    let start = class(lines, p, big);
    if start == 3 {
        p = next(lines, p).unwrap_or(p);
    } else {
        while start != 0 && class(lines, p, big) == start {
            let Some(n) = next(lines, p) else { return p };
            p = n;
        }
    }
    while class(lines, p, big) == 0 {
        let Some(n) = next(lines, p) else { break };
        p = n;
    }
    p
}

/// The last character of this word, or of the next one if already there.
/// `stay` keeps a cursor that is already on the last character (for "cw").
fn word_end(lines: &[Vec<char>], mut p: Pos, big: bool, stay: bool) -> Pos {
    if !stay {
        p = next(lines, p).unwrap_or(p);
    }
    while matches!(class(lines, p, big), 0 | 3) {
        let Some(n) = next(lines, p) else { return p };
        p = n;
    }
    let kind = class(lines, p, big);
    while let Some(n) = next(lines, p) {
        if n.0 != p.0 || class(lines, n, big) != kind {
            break;
        }
        p = n;
    }
    p
}

fn word_back(lines: &[Vec<char>], mut p: Pos, big: bool) -> Pos {
    let Some(n) = prev(lines, p) else { return p };
    p = n;
    while class(lines, p, big) == 0 {
        let Some(n) = prev(lines, p) else { return p };
        p = n;
    }
    let kind = class(lines, p, big);
    if kind == 3 {
        return p;
    }
    while let Some(n) = prev(lines, p) {
        if n.0 != p.0 || class(lines, n, big) != kind {
            break;
        }
        p = n;
    }
    p
}

/// The bracket around `p`: the nearest `open` before it that is not closed,
/// and the `close` that matches it.
fn brackets(lines: &[Vec<char>], p: Pos, open: char, close: char) -> Option<(Pos, Pos)> {
    let at = |p: Pos| lines[p.0].get(p.1).copied();
    let mut start = p;
    if at(start) != Some(open) {
        let mut depth = 0;
        loop {
            start = prev(lines, start)?;
            match at(start) {
                Some(c) if c == close => depth += 1,
                Some(c) if c == open && depth == 0 => break,
                Some(c) if c == open => depth -= 1,
                _ => {}
            }
        }
    }
    Some((start, matching(lines, start, open, close)?))
}

/// Walk forwards from an `open` to its `close`.
fn matching(lines: &[Vec<char>], mut p: Pos, open: char, close: char) -> Option<Pos> {
    let mut depth = 0;
    loop {
        match lines[p.0].get(p.1) {
            Some(&c) if c == open => depth += 1,
            Some(&c) if c == close => {
                depth -= 1;
                if depth == 0 {
                    return Some(p);
                }
            }
            _ => {}
        }
        p = next(lines, p)?;
    }
}

/// "iw", "a(" and the like: the range (end not included).
fn object(lines: &[Vec<char>], p: Pos, around: bool, what: char) -> Option<(Pos, Pos)> {
    let line = &lines[p.0];
    let (row, col) = p;
    match what {
        'w' | 'W' => {
            let big = what == 'W';
            let col = col.min(line.len().checked_sub(1)?);
            let kind = class(lines, (row, col), big);
            let same = |c: usize| class(lines, (row, c), big) == kind;
            let mut a = col;
            while a > 0 && same(a - 1) {
                a -= 1;
            }
            let mut b = col + 1;
            while b < line.len() && same(b) {
                b += 1;
            }
            if around {
                let end = b;
                while b < line.len() && line[b].is_whitespace() {
                    b += 1;
                }
                if b == end {
                    while a > 0 && line[a - 1].is_whitespace() {
                        a -= 1;
                    }
                }
            }
            Some(((row, a), (row, b)))
        }
        '"' | '\'' | '`' => {
            let quotes: Vec<usize> = (0..line.len())
                .filter(|&i| line[i] == what && (i == 0 || line[i - 1] != '\\'))
                .collect();
            let mut pairs = (1..quotes.len())
                .step_by(2)
                .map(|i| (quotes[i - 1], quotes[i]));
            let (open, close) = pairs.find(|pair| col <= pair.1)?;
            let skip = !around as usize;
            Some(((row, open + skip), (row, close + 1 - skip)))
        }
        _ => {
            let (open, close) = match what {
                '(' | ')' | 'b' => ('(', ')'),
                '[' | ']' => ('[', ']'),
                '{' | '}' | 'B' => ('{', '}'),
                '<' | '>' => ('<', '>'),
                _ => return None,
            };
            let (a, b) = brackets(lines, p, open, close)?;
            if around {
                Some((a, (b.0, b.1 + 1)))
            } else {
                Some(((a.0, a.1 + 1), b))
            }
        }
    }
}

fn first_text(line: &[char]) -> usize {
    line.iter().position(|c| !c.is_whitespace()).unwrap_or(0)
}

impl Editor {
    fn vi_on(&self) -> bool {
        self.config.vi_mode && !self.in_tree && self.has_file()
    }

    /// Visual mode, or text selected with the mouse or Shift.
    fn visual(&self) -> bool {
        matches!(self.vi.mode, Mode::Visual | Mode::Lines) || self.selection().is_some()
    }

    /// Ctrl+R, Ctrl+D and Ctrl+U mean redo and half pages in normal mode,
    /// ahead of whatever they are bound to.
    pub(super) fn vi_takes(&self, key: &Key) -> bool {
        self.vi_on()
            && self.vi.mode != Mode::Insert
            && !self.prompting()
            && matches!(key, Key::Ctrl('r' | 'd' | 'u'))
    }

    /// The word shown in the status bar.
    pub(super) fn vi_label(&self) -> &'static str {
        if !self.vi_on() {
            return "";
        }
        match self.vi.mode {
            Mode::Normal => "NORMAL  ",
            Mode::Insert => "INSERT  ",
            Mode::Visual => "VISUAL  ",
            Mode::Lines => "VISUAL LINE  ",
        }
    }

    /// Leave any mode, before the text on screen changes to another file.
    pub(super) fn vi_reset(&mut self) {
        if self.vi.mode != Mode::Normal {
            self.anchor = None;
        }
        self.vi.mode = Mode::Normal;
        self.vi.keys.clear();
        self.buf.end_group();
    }

    /// The selection can be taken away by other keys (cut, undo, a command).
    pub(super) fn vi_sync(&mut self) {
        if matches!(self.vi.mode, Mode::Visual | Mode::Lines) && self.anchor.is_none() {
            self.vi.mode = Mode::Normal;
        }
    }

    /// In normal mode the cursor sits on a character, not after the last one.
    pub(super) fn vi_clamp(&mut self) {
        let typing = self.vi.mode == Mode::Insert || self.column.is_some();
        if !self.vi_on() || typing || self.selection().is_some() {
            return;
        }
        let len = self.line_len(self.cur.0);
        if len > 0 && self.cur.1 >= len {
            self.cur.1 = len - 1;
            if self.anchor.is_some() {
                self.anchor = Some(self.cur);
            }
        }
    }

    /// A key while vi mode is on. False if the editor should act on it as usual.
    pub(super) fn vi_key(&mut self, key: &Key) -> bool {
        if !self.vi_on() {
            return false;
        }
        if self.vi.mode == Mode::Insert {
            // Commands such as Ctrl+S, and moving in the suggestion list, are
            // not part of what was typed.
            let command = matches!(key, Key::Ctrl(_) | Key::F(_) | Key::Complete)
                || (self.menu.is_some() && matches!(key, Key::Up | Key::Down));
            self.vi.forget |= self.column.is_some();
            if !self.vi.replaying && !command {
                self.vi.record.push(key.clone());
            }
            if *key != Key::Esc {
                return false;
            }
            self.menu = None;
            self.vi.mode = Mode::Normal;
            match self.column {
                // Several cursors stay; another Esc ends them.
                Some((first, x)) => self.set_column(first, x.saturating_sub(1)),
                None => self.set_cursor((self.cur.0, self.cur.1.saturating_sub(1))),
            }
            self.vi_finish();
            return true;
        }
        if self.column.is_some() {
            if self.vi_column_key(key) {
                return true;
            }
            if matches!(key, Key::Char(_) | Key::Enter) {
                self.column = None; // any other command is for one cursor
            }
        }
        let selected = self.visual();
        let c = match key {
            Key::Char(c) => *c,
            Key::Left | Key::Backspace => 'h',
            Key::Right => 'l',
            Key::Up => 'k',
            Key::Down => 'j',
            Key::Home => '0',
            Key::End => '$',
            Key::Delete => 'x',
            Key::Enter => '\n',
            Key::Esc => {
                self.vi_reset();
                self.anchor = None;
                self.message.clear();
                return true;
            }
            Key::Ctrl('r') => {
                self.vi_reset();
                self.anchor = None;
                if let Some(p) = self.buf.redo() {
                    self.set_cursor(p);
                }
                return true;
            }
            Key::Ctrl(c @ ('d' | 'u')) => {
                let half = (self.layout.2 / 2).max(1) as isize;
                self.vertical(if *c == 'd' { half } else { -half });
                return true;
            }
            Key::PageUp | Key::PageDown => {
                // Keeps a selection, unlike the usual handling.
                let page = self.layout.2.max(1) as isize;
                self.vertical(if *key == Key::PageUp { -page } else { page });
                return true;
            }
            // Indent the selected lines.
            Key::Tab if selected => {
                self.shift_block(true);
                return true;
            }
            Key::Tab | Key::Complete => return true,
            // Copying ends visual mode, as "y" does.
            Key::Ctrl('c') if selected => {
                self.handle_selection(key);
                self.vi_reset();
                self.anchor = None;
                return true;
            }
            // Everything else (Ctrl+S, F6, Shift+arrows...) works as usual.
            _ => return false,
        };
        if c == '\n' {
            self.vertical(1);
            self.set_cursor((self.cur.0, first_text(&self.buf.lines[self.cur.0])));
            return true;
        }
        if self.vi.keys.is_empty() && !self.vi.replaying {
            self.vi.record.clear();
            self.vi.forget = false;
            self.vi.before = self.buf.edits();
        }
        if !self.vi.replaying {
            self.vi.record.push(key.clone());
        }
        self.vi.keys.push(if c == ' ' { 'l' } else { c });
        match parse(&self.vi.keys, self.visual()) {
            Parse::More => {}
            Parse::Bad => self.vi.keys.clear(),
            Parse::Done(command) => {
                self.vi.keys.clear();
                self.message.clear();
                self.vi_run(command);
            }
        }
        true
    }

    /// A change is complete: close its undo step and remember it for ".".
    fn vi_finish(&mut self) {
        self.buf.end_group();
        if !self.vi.replaying && !self.vi.forget && self.buf.edits() != self.vi.before {
            self.vi.last = std::mem::take(&mut self.vi.record);
        }
    }

    /// A suggestion was accepted while typing: record its effect, not the key.
    pub(super) fn vi_accepted(&mut self, typed: usize, insert: &str) {
        if self.vi.mode == Mode::Insert && !self.vi.replaying {
            self.vi.record.pop();
            self.vi.record.extend((0..typed).map(|_| Key::Backspace));
            self.vi.record.push(Key::Paste(insert.to_string()));
        }
    }

    fn insert_mode(&mut self, at: Pos) {
        self.anchor = None;
        self.vi.mode = Mode::Insert;
        self.set_cursor(at);
    }

    /// Where a motion goes. None if it cannot move there.
    fn motion(&mut self, p: &Parsed) -> Option<(Pos, Span)> {
        use Span::*;
        let (row, col) = self.cur;
        let count = p.count.unwrap_or(1);
        let last = self.buf.lines.len() - 1;
        let lines = &self.buf.lines;
        let len = lines[row].len();
        let repeat = |step: &dyn Fn(Pos) -> Pos| (0..count).fold(self.cur, |at, _| step(at));
        let line = |to: usize| (to, first_text(&lines[to]));
        Some(match p.name {
            'h' => ((row, col.saturating_sub(count)), Exclusive),
            'l' => ((row, (col + count).min(len)), Exclusive),
            'j' | 'k' => {
                let to = if p.name == 'j' {
                    (row + count).min(last)
                } else {
                    row.saturating_sub(count)
                };
                ((to, col_at(&lines[to], self.want_x)), Whole)
            }
            'w' | 'W' => {
                let big = p.name == 'W';
                (repeat(&|at| word_forward(lines, at, big)), Exclusive)
            }
            'b' | 'B' => {
                let big = p.name == 'B';
                (repeat(&|at| word_back(lines, at, big)), Exclusive)
            }
            'e' | 'E' => {
                let big = p.name == 'E';
                (repeat(&|at| word_end(lines, at, big, false)), Inclusive)
            }
            '0' => ((row, 0), Exclusive),
            '^' => ((row, first_text(&lines[row])), Exclusive),
            '$' => {
                let to = (row + count - 1).min(last);
                ((to, lines[to].len().saturating_sub(1)), Inclusive)
            }
            'G' => (line(p.count.map_or(last, |n| (n - 1).min(last))), Whole),
            'g' => (line((count - 1).min(last)), Whole),
            '{' | '}' => {
                let mut to = row;
                for _ in 0..count {
                    loop {
                        let step = if p.name == '}' {
                            (to < last).then(|| to + 1)
                        } else {
                            to.checked_sub(1)
                        };
                        let Some(n) = step else { break };
                        to = n;
                        if lines[to].is_empty() {
                            break;
                        }
                    }
                }
                ((to, 0), Exclusive)
            }
            '%' => {
                const PAIRS: [(char, char); 3] = [('(', ')'), ('[', ']'), ('{', '}')];
                let found = (col..len).find_map(|i| {
                    PAIRS
                        .iter()
                        .find(|pair| pair.0 == lines[row][i] || pair.1 == lines[row][i])
                        .map(|pair| (i, *pair))
                });
                let (i, (open, close)) = found?;
                let to = if lines[row][i] == open {
                    matching(lines, (row, i), open, close)?
                } else {
                    brackets(lines, (row, i), open, close)?.0
                };
                (to, Inclusive)
            }
            'f' | 'F' | 't' | 'T' | ';' | ',' => {
                let (kind, target) = match p.arg {
                    Some(c) => {
                        self.vi.find = Some((p.name, c));
                        (p.name, c)
                    }
                    None => {
                        let (kind, c) = self.vi.find?;
                        let flipped = if p.name == ',' {
                            match kind {
                                'f' => 'F',
                                'F' => 'f',
                                't' => 'T',
                                _ => 't',
                            }
                        } else {
                            kind
                        };
                        (flipped, c)
                    }
                };
                let line = &self.buf.lines[row];
                let forward = kind.is_ascii_lowercase();
                // Repeating "t" must not stick on the character it stopped at.
                let skip = (p.arg.is_none() && kind.eq_ignore_ascii_case(&'t')) as usize;
                let mut matches: Box<dyn Iterator<Item = usize>> = if forward {
                    Box::new((col + 1 + skip..line.len()).filter(|&i| line[i] == target))
                } else {
                    Box::new(
                        (0..col.saturating_sub(skip))
                            .rev()
                            .filter(|&i| line[i] == target),
                    )
                };
                let found = matches.nth(count - 1)?;
                let stop = match kind {
                    't' => found - 1,
                    'T' => found + 1,
                    _ => found,
                };
                ((row, stop), if forward { Inclusive } else { Exclusive })
            }
            _ => return None,
        })
    }

    fn vi_run(&mut self, p: Parsed) {
        let visual = self.visual();
        // "." must not record itself, and a selection cannot be replayed.
        self.vi.forget |= visual || p.name == '.';
        if visual {
            self.vi_visual(p);
        } else if let Some(op) = p.operator {
            self.vi_operator(op, &p);
        } else {
            self.vi_command(p);
        }
        if self.vi.mode != Mode::Insert {
            self.vi_finish();
        }
    }

    /// d, c, y, < or > followed by a motion, a text object or itself.
    fn vi_operator(&mut self, op: char, p: &Parsed) {
        let count = p.count.unwrap_or(1);
        let last = self.buf.lines.len() - 1;
        let from = self.cur;
        if p.name == op {
            return self.vi_lines(op, from.0, (from.0 + count - 1).min(last));
        }
        if matches!(p.name, 'i' | 'a') {
            let Some(what) = p.arg else { return };
            let Some((a, b)) = object(&self.buf.lines, from, p.name == 'a', what) else {
                return;
            };
            // The inside of a block on its own lines is taken as whole lines.
            let alone = a.1 >= self.buf.lines[a.0].len()
                && b.1 <= first_text(&self.buf.lines[b.0])
                && b.0 > a.0 + 1;
            return if alone {
                self.vi_lines(op, a.0 + 1, b.0 - 1)
            } else {
                self.vi_range(op, a, b)
            };
        }
        let on_word = class(&self.buf.lines, from, false) != 0;
        let (to, span) = if op == 'c' && matches!(p.name, 'w' | 'W') && on_word {
            // "cw" changes to the end of the word and leaves the space after it.
            let big = p.name == 'W';
            let lines = &self.buf.lines;
            let mut to = word_end(lines, from, big, true);
            for _ in 1..count {
                to = word_end(lines, to, big, false);
            }
            (to, Span::Inclusive)
        } else {
            let Some(found) = self.motion(p) else { return };
            found
        };
        if span == Span::Whole {
            return self.vi_lines(op, from.0.min(to.0), from.0.max(to.0));
        }
        let (a, mut b) = (from.min(to), from.max(to));
        if span == Span::Inclusive {
            b.1 = (b.1 + 1).min(self.buf.lines[b.0].len());
        }
        // "dw" on the last word of a line does not join the next line to it.
        if matches!(p.name, 'w' | 'W') && b.0 > a.0 {
            b = (a.0, self.buf.lines[a.0].len());
        }
        self.vi_range(op, a, b);
    }

    /// Apply an operator to the text from `a` up to, not including, `b`.
    fn vi_range(&mut self, op: char, a: Pos, b: Pos) {
        if op == '<' || op == '>' {
            return self.vi_lines(op, a.0, b.0);
        }
        self.buf.begin_group();
        (self.anchor, self.cur) = (Some(a), b);
        // Take exactly a..b, without visual mode's extra character.
        self.vi.mode = Mode::Normal;
        if let Some(text) = self.selected_text() {
            self.set_clipboard(text);
        }
        self.anchor = None;
        if op == 'y' {
            self.set_cursor(a);
            return;
        }
        if a != b {
            self.cur = b;
            self.replace_selection(a, b, "");
        }
        self.set_cursor(a);
        if op == 'c' {
            self.insert_mode(a);
        }
    }

    /// Apply an operator to whole lines.
    fn vi_lines(&mut self, op: char, first: usize, last: usize) {
        self.buf.begin_group();
        self.anchor = None;
        self.vi.mode = Mode::Normal;
        if op == '<' || op == '>' {
            (self.anchor, self.cur) = (Some((first, 0)), (last, self.line_len(last)));
            self.shift_block(op == '>');
            self.anchor = None;
            self.set_cursor((first, first_text(&self.buf.lines[first])));
            return;
        }
        let mut text: String = self.buf.lines[first..=last]
            .iter()
            .map(|l| l.iter().chain(['\n'].iter()).collect::<String>())
            .collect();
        let count = last - first + 1;
        match op {
            'y' => {
                self.set_clipboard(std::mem::take(&mut text));
                self.message = format!("{count} line(s) copied");
                self.set_cursor((first, self.cur.1));
            }
            'd' => {
                self.set_clipboard(text);
                let everything = count == self.buf.lines.len();
                let keep = if everything { vec![Vec::new()] } else { vec![] };
                self.buf.replace(first, count, keep, self.cur, (first, 0));
                let row = first.min(self.buf.lines.len() - 1);
                self.set_cursor((row, first_text(&self.buf.lines[row])));
            }
            _ => {
                self.set_clipboard(text);
                let indent = first_text(&self.buf.lines[first]);
                let line = self.buf.lines[first][..indent].to_vec();
                self.buf
                    .replace(first, count, vec![line], self.cur, (first, indent));
                self.insert_mode((first, indent));
            }
        }
    }

    fn vi_paste(&mut self, after: bool, count: usize) {
        let text = self.clipboard.repeat(count.min(1000));
        if text.is_empty() {
            return;
        }
        let (row, col) = self.cur;
        if self.clipboard.ends_with('\n') {
            // Whole lines go below or above this one.
            let new: Vec<Vec<char>> = text.lines().map(|l| l.chars().collect()).collect();
            let at = row + after as usize;
            let indent = first_text(&new[0]);
            self.buf.replace(at, 0, new, self.cur, (at, indent));
            self.set_cursor((at, indent));
        } else {
            let col = (col + after as usize).min(self.line_len(row));
            let end = self.buf.insert((row, col), &text);
            self.set_cursor((end.0, end.1.saturating_sub(1)));
        }
    }

    /// Commands that are not an operator.
    fn vi_command(&mut self, p: Parsed) {
        let count = p.count.unwrap_or(1);
        let (row, col) = self.cur;
        let len = self.line_len(row);
        let shorthand = |op, name| Parsed {
            count: p.count,
            operator: Some(op),
            name,
            arg: None,
        };
        match p.name {
            'i' | 'a' | 'I' | 'A' => {
                self.buf.begin_group();
                let col = match p.name {
                    'i' => col,
                    'a' => (col + 1).min(len),
                    'I' => first_text(&self.buf.lines[row]),
                    _ => len,
                };
                self.insert_mode((row, col));
            }
            'o' | 'O' => {
                self.buf.begin_group();
                let line = &self.buf.lines[row];
                let mut indent = line[..first_text(line)].to_vec();
                if line.iter().all(|c| c.is_whitespace()) {
                    indent = line.clone();
                }
                let opens = line.iter().rev().find(|c| !c.is_whitespace()) == Some(&'{');
                if p.name == 'o' && opens {
                    indent.extend(std::iter::repeat_n(' ', tab()));
                }
                let at = row + (p.name == 'o') as usize;
                let end = (at, indent.len());
                self.buf.replace(at, 0, vec![indent], self.cur, end);
                self.insert_mode(end);
            }
            'x' => self.vi_operator('d', &shorthand('d', 'l')),
            'X' => self.vi_operator('d', &shorthand('d', 'h')),
            's' => self.vi_operator('c', &shorthand('c', 'l')),
            'S' => self.vi_operator('c', &shorthand('c', 'c')),
            'D' => self.vi_operator('d', &shorthand('d', '$')),
            'C' => self.vi_operator('c', &shorthand('c', '$')),
            'Y' => self.vi_operator('y', &shorthand('y', 'y')),
            'r' => {
                let Some(c) = p.arg else { return };
                if col + count > len {
                    return;
                }
                let mut line = self.buf.lines[row].clone();
                line[col..col + count].fill(c);
                let end = (row, col + count - 1);
                self.buf.replace(row, 1, vec![line], self.cur, end);
                self.set_cursor(end);
            }
            '~' => {
                let mut line = self.buf.lines[row].clone();
                let to = (col + count).min(len);
                for c in &mut line[col.min(to)..to] {
                    *c = swap_case(*c);
                }
                self.buf.replace(row, 1, vec![line], self.cur, (row, to));
                self.set_cursor((row, to));
            }
            'J' => self.vi_join(count.max(2) - 1),
            'p' | 'P' => self.vi_paste(p.name == 'p', count),
            'u' => {
                for _ in 0..count {
                    if let Some(at) = self.buf.undo() {
                        self.set_cursor(at);
                    }
                }
            }
            '.' => self.vi_repeat(count),
            'v' | 'V' => {
                self.anchor = Some(self.cur);
                self.vi.mode = if p.name == 'v' {
                    Mode::Visual
                } else {
                    Mode::Lines
                };
            }
            '/' => self.search = Some(String::new()),
            'n' => self.find(true),
            'N' => self.find_back(),
            '*' => {
                if let Some((a, b)) = object(&self.buf.lines, self.cur, false, 'w') {
                    self.last_search = self.buf.lines[a.0][a.1..b.1].iter().collect();
                    self.find(true);
                }
            }
            ':' => self.vi.command = Some(String::new()),
            'Z' => match p.arg {
                Some('Z') => self.ex("x"),
                Some('Q') => self.ex("q!"),
                _ => {}
            },
            _ => {
                if let Some((to, span)) = self.motion(&p) {
                    let keep = self.want_x;
                    self.set_cursor(to);
                    // Up and down remember the column; "$" stays at the ends.
                    if span == Span::Whole && matches!(p.name, 'j' | 'k') {
                        self.want_x = keep;
                    } else if p.name == '$' {
                        self.want_x = usize::MAX;
                    }
                }
            }
        }
    }

    fn vi_join(&mut self, count: usize) {
        self.buf.begin_group();
        for _ in 0..count {
            let row = self.cur.0;
            if row + 1 >= self.buf.lines.len() {
                break;
            }
            let mut line = self.buf.lines[row].clone();
            while line.last().is_some_and(|c| c.is_whitespace()) {
                line.pop();
            }
            let col = line.len();
            let next = &self.buf.lines[row + 1];
            let rest = &next[first_text(next)..];
            if !line.is_empty() && !rest.is_empty() && rest[0] != ')' {
                line.push(' ');
            }
            line.extend_from_slice(rest);
            self.buf.replace(row, 2, vec![line], self.cur, (row, col));
            self.set_cursor((row, col));
        }
    }

    fn vi_repeat(&mut self, count: usize) {
        if self.vi.replaying {
            return;
        }
        let keys = self.vi.last.clone();
        self.vi.replaying = true;
        for _ in 0..count.min(1000) {
            for key in &keys {
                self.handle(key.clone());
            }
        }
        self.vi.replaying = false;
    }

    /// A cursor on each selected line, at their common indent or past the
    /// longest of them.
    fn vi_cursors(&mut self, first: usize, last: usize, after: bool) {
        let rows = &self.buf.lines[first..=last];
        let x = if after {
            rows.iter().map(|l| screen_x(l, l.len())).max()
        } else {
            rows.iter()
                .filter(|l| l.iter().any(|c| !c.is_whitespace()))
                .map(|l| screen_x(l, first_text(l)))
                .min()
        };
        self.vi_reset();
        self.buf.begin_group();
        self.anchor = None;
        self.vi.mode = Mode::Insert;
        self.cur.0 = last;
        self.set_column(first, x.unwrap_or(0));
        self.message = format!("{} cursors (Esc twice to finish)", last - first + 1);
    }

    /// Normal-mode keys while there are several cursors. False ends that mode.
    fn vi_column_key(&mut self, key: &Key) -> bool {
        let Some((first, x)) = self.column else {
            return false;
        };
        if self.vi.keys == "r" {
            self.vi.keys.clear();
            if let Key::Char(c) = key {
                self.buf.begin_group();
                self.handle_column(&Key::Delete);
                self.handle_column(&Key::Char(*c));
                self.handle_column(&Key::Left);
                self.buf.end_group();
            }
            return true;
        }
        let end = |e: &Editor| {
            let rows = first.min(e.cur.0)..=first.max(e.cur.0);
            let widest = rows.map(|r| screen_x(&e.buf.lines[r], e.line_len(r))).max();
            widest.unwrap_or(0)
        };
        match key {
            Key::Char('h') | Key::Left => {
                self.handle_column(&Key::Left);
            }
            Key::Char('l' | ' ') | Key::Right => {
                self.handle_column(&Key::Right);
            }
            Key::Char('j') | Key::Down => self.add_cursor(1),
            Key::Char('k') | Key::Up => self.add_cursor(-1),
            Key::Char('0') | Key::Home => self.set_column(first, 0),
            Key::Char('$') | Key::End => {
                let x = end(self).saturating_sub(1);
                self.set_column(first, x);
            }
            Key::Char('x') | Key::Delete => {
                self.handle_column(&Key::Delete);
            }
            Key::Char('X') | Key::Backspace => {
                self.handle_column(&Key::Backspace);
            }
            Key::Char('r') => self.vi.keys.push('r'),
            Key::Char('p' | 'P') => {
                if matches!(key, Key::Char('p')) {
                    self.handle_column(&Key::Right);
                }
                if !self.handle_column(&Key::Ctrl('v')) {
                    return false;
                }
            }
            Key::Char(c @ ('i' | 'a' | 'I' | 'A')) => {
                let x = match c {
                    'a' => x + 1,
                    'A' => end(self),
                    _ => x,
                };
                self.buf.begin_group();
                self.vi.mode = Mode::Insert;
                self.set_column(first, x);
            }
            Key::Esc => {
                self.column = None;
                self.message.clear();
            }
            _ => return false,
        }
        true
    }

    fn vi_visual(&mut self, p: Parsed) {
        let Some(anchor) = self.anchor else {
            return self.vi_reset();
        };
        let (first, last) = (anchor.0.min(self.cur.0), anchor.0.max(self.cur.0));
        let lines = self.vi.mode == Mode::Lines;
        let selection = self.selection();
        match p.name {
            'd' | 'x' | 'c' | 's' | 'y' | '<' | '>' => {
                let op = match p.name {
                    'x' => 'd',
                    's' => 'c',
                    other => other,
                };
                if lines || op == '<' || op == '>' {
                    self.vi_lines(op, first, last);
                } else if let Some((a, b)) = selection {
                    self.vi_range(op, a, b);
                }
            }
            '~' | 'u' | 'U' => {
                let Some((a, b)) = selection else { return };
                let mut new = self.buf.lines[a.0..=b.0].to_vec();
                for (i, line) in new.iter_mut().enumerate() {
                    let row = a.0 + i;
                    let from = if row == a.0 { a.1 } else { 0 };
                    let to = if row == b.0 { b.1 } else { line.len() };
                    for c in &mut line[from..to] {
                        *c = match p.name {
                            'u' => c.to_lowercase().next().unwrap_or(*c),
                            'U' => c.to_uppercase().next().unwrap_or(*c),
                            _ => swap_case(*c),
                        };
                    }
                }
                self.vi_reset();
                self.buf.replace(a.0, b.0 - a.0 + 1, new, self.cur, a);
                self.set_cursor(a);
            }
            'p' => {
                let Some((a, b)) = selection else { return };
                let text = self.clipboard.trim_end_matches('\n').to_string();
                self.vi_reset();
                self.replace_selection(a, b, &text);
            }
            'J' => {
                self.vi_reset();
                self.set_cursor((first, 0));
                self.vi_join((last - first).max(1));
            }
            'o' => {
                let at = self.cur;
                self.set_cursor(anchor);
                self.anchor = Some(at);
            }
            'v' | 'V' => {
                let wanted = if p.name == 'v' {
                    Mode::Visual
                } else {
                    Mode::Lines
                };
                if self.vi.mode == wanted {
                    self.vi_reset();
                } else {
                    self.vi.mode = wanted;
                }
            }
            ':' => self.vi.command = Some(String::new()),
            'I' | 'A' => self.vi_cursors(first, last, p.name == 'A'),
            '(' | '[' | '"' | '\'' => {
                self.surround(p.name);
                self.vi_reset();
            }
            'i' | 'a' => {
                let Some(what) = p.arg else { return };
                if let Some((a, b)) = object(&self.buf.lines, self.cur, p.name == 'a', what) {
                    if a != b {
                        self.anchor = Some(a);
                        self.vi.mode = Mode::Visual;
                        self.set_cursor(prev(&self.buf.lines, b).unwrap_or(b));
                    }
                }
            }
            _ => {
                if let Some((to, _)) = self.motion(&p) {
                    if self.vi.mode == Mode::Normal {
                        self.vi.mode = Mode::Visual; // selected with the mouse
                    }
                    let keep = self.want_x;
                    self.set_cursor(to);
                    if matches!(p.name, 'j' | 'k') {
                        self.want_x = keep;
                    }
                }
            }
        }
    }

    pub(super) fn handle_command(&mut self, key: Key) {
        let Some(mut line) = self.vi.command.take() else {
            return;
        };
        match key {
            Key::Esc => return self.vi_reset(),
            Key::Enter => {
                self.vi_reset();
                return self.ex(line.trim());
            }
            Key::Backspace if line.is_empty() => return,
            key => type_into(&mut line, key),
        }
        self.vi.command = Some(line);
    }

    /// A ":" command.
    fn ex(&mut self, line: &str) {
        let (name, rest) = line
            .split_once(' ')
            .map_or((line, ""), |(a, b)| (a, b.trim()));
        if let Some(command) = line.strip_prefix('!') {
            self.shell_pending = Some(command.trim().to_string());
            return;
        }
        if let Ok(n) = line.parse::<usize>() {
            let row = n.saturating_sub(1).min(self.buf.lines.len() - 1);
            return self.set_cursor((row, first_text(&self.buf.lines[row])));
        }
        match name {
            "" | "noh" => {}
            "w" => {
                self.save();
            }
            "wa" => {
                if self.save_all() {
                    self.message = "Saved".into();
                }
            }
            "q" if self.unsaved() > 0 => {
                self.message = "Unsaved changes: :wq saves them, :q! throws them away".into();
            }
            "q" | "q!" | "qa" | "qa!" => {
                if name == "qa" && self.unsaved() > 0 {
                    self.message = "Unsaved changes: use :wqa or :qa!".into();
                } else {
                    self.done = true;
                }
            }
            "wq" | "x" | "wqa" | "xa" => self.done = self.save_all(),
            "e" | "edit" if !rest.is_empty() => {
                let folder = self
                    .path
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_default();
                self.switch_to(&folder.join(rest));
            }
            "sh" | "shell" => self.shell_pending = Some(String::new()),
            "update" => self.install_update(),
            _ => self.substitute(line),
        }
    }

    /// ":s/old/new/" changes this line, ":%s/old/new/g" the whole file.
    /// The text is taken as it is, not as a pattern.
    fn substitute(&mut self, line: &str) {
        let (whole, rest) = match line.strip_prefix('%') {
            Some(rest) => (true, rest),
            None => (false, line),
        };
        let mut parts = rest.strip_prefix("s/").map(|r| r.split('/'));
        let old = parts.as_mut().and_then(Iterator::next).unwrap_or("");
        if old.is_empty() {
            self.message = format!("Not a command: {line}");
            return;
        }
        let new = parts.as_mut().and_then(Iterator::next).unwrap_or("");
        let every = parts.as_mut().and_then(Iterator::next) == Some("g");
        let (first, last) = if whole {
            (0, self.buf.lines.len() - 1)
        } else {
            (self.cur.0, self.cur.0)
        };
        let mut count = 0;
        let changed: Vec<Vec<char>> = self.buf.lines[first..=last]
            .iter()
            .map(|l| {
                let text: String = l.iter().collect();
                let found = text.matches(old).count();
                let found = if every { found } else { found.min(1) };
                count += found;
                text.replacen(old, new, found).chars().collect()
            })
            .collect();
        if count == 0 {
            self.message = format!("Not found: {old}");
            return;
        }
        self.buf
            .replace(first, last - first + 1, changed, self.cur, (self.cur.0, 0));
        self.set_cursor(self.cur);
        self.message = format!("{count} replaced");
    }
}

fn swap_case(c: char) -> char {
    let swapped = if c.is_lowercase() {
        c.to_uppercase().next()
    } else {
        c.to_lowercase().next()
    };
    swapped.unwrap_or(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor(text: &str) -> Editor {
        let mut e = Editor::blank(std::env::temp_dir(), false);
        e.config.vi_mode = true;
        e.buf = Buffer::from_text(text);
        e.path = "t.rs".into();
        e.lang = Lang::Rust;
        e.layout = (0, 2, 20);
        e
    }

    /// `¤` is Esc, `\n` is Enter and `§r` is Ctrl+R.
    fn keys(e: &mut Editor, typed: &str) {
        let mut control = false;
        for c in typed.chars() {
            if control {
                e.handle(Key::Ctrl(c.to_ascii_lowercase()));
                control = false;
                continue;
            }
            match c {
                '§' => control = true,
                '¤' => e.handle(Key::Esc),
                '\n' => e.handle(Key::Enter),
                c => e.handle(Key::Char(c)),
            }
        }
    }

    fn after(text: &str, typed: &str) -> String {
        let mut e = editor(text);
        keys(&mut e, typed);
        e.buf.text()
    }

    #[test]
    fn motions_and_operators() {
        let text = "let one = two;\n  next(a, b)\nlast";
        assert_eq!(after(text, "dw"), "one = two;\n  next(a, b)\nlast");
        assert_eq!(after(text, "wcwx¤"), "let x = two;\n  next(a, b)\nlast");
        assert_eq!(after(text, "2dd"), "last");
        assert_eq!(after(text, "jD"), "let one = two;\n\nlast");
        assert_eq!(after(text, "Gdd"), "let one = two;\n  next(a, b)");
        assert_eq!(after(text, "dG"), "");
        assert_eq!(after(text, "jfadi("), "let one = two;\n  next()\nlast");
        assert_eq!(after(text, "f=d$"), "let one \n  next(a, b)\nlast");
        assert_eq!(after(text, "dt="), "= two;\n  next(a, b)\nlast");
        assert_eq!(after(text, "3x"), " one = two;\n  next(a, b)\nlast");
        assert_eq!(after(text, "rL~"), "let one = two;\n  next(a, b)\nlast");
        assert_eq!(after(text, "$daw"), "let one = two\n  next(a, b)\nlast");
        assert_eq!(after("a\n  b\nc", "J"), "a b\nc");
        assert_eq!(
            after("fn f() {\n    one();\n    two();\n}", "jdi{"),
            "fn f() {\n}"
        );
        assert_eq!(after("x = \"old\";", "ci\"new¤"), "x = \"new\";");
    }

    #[test]
    fn insert_undo_and_repeat() {
        let mut e = editor("a\nb");
        keys(&mut e, "Ahello¤");
        assert_eq!(e.buf.text(), "ahello\nb");
        assert_eq!(e.cur, (0, 5));
        keys(&mut e, "j.");
        assert_eq!(e.buf.text(), "ahello\nbhello");
        keys(&mut e, ".u");
        assert_eq!(e.buf.text(), "ahello\nbhello"); // "." works twice
        keys(&mut e, "u");
        assert_eq!(e.buf.text(), "ahello\nb"); // one step for the whole insert
        keys(&mut e, "u");
        assert_eq!(e.buf.text(), "a\nb");
        keys(&mut e, "§r");
        assert_eq!(e.buf.text(), "ahello\nb");
        keys(&mut e, "ggonew¤");
        assert_eq!(e.buf.text(), "ahello\nnew\nb");
        keys(&mut e, "cwz¤u");
        assert_eq!(e.buf.text(), "ahello\nnew\nb"); // change and typing together
    }

    #[test]
    fn copy_paste_and_visual() {
        assert_eq!(after("a\nb", "yyp"), "a\na\nb");
        assert_eq!(after("a\nb", "ddp"), "b\na");
        assert_eq!(after("abc def", "yw$p"), "abc defabc ");
        assert_eq!(after("abcdef", "vlld"), "def");
        assert_eq!(after("abcdef", "$vhhd"), "abc");
        assert_eq!(after("a\nb\nc", "Vjd"), "c");
        assert_eq!(after("a\nb\nc", "Vj>"), "    a\n    b\nc");
        assert_eq!(after("abc def", "viwU"), "ABC def");
        assert_eq!(after("abc", "v¤x"), "bc");
        assert_eq!(after("abcdef", "xvld."), "ef"); // "." still means "x"
    }

    #[test]
    fn colon_commands() {
        assert_eq!(after("aa\naa", ":s/a/b/\n"), "ba\naa");
        assert_eq!(after("aa\naa", ":%s/a/b/g\n"), "bb\nbb");
        let mut e = editor("one\ntwo\nthree");
        keys(&mut e, ":3\n");
        assert_eq!(e.cur.0, 2);
        keys(&mut e, "x:q\n");
        assert!(!e.done, "unsaved work must not be dropped");
        keys(&mut e, ":!ls\n");
        assert_eq!(e.shell_pending.as_deref(), Some("ls"));
        keys(&mut e, ":q!\n");
        assert!(e.done);
    }

    #[test]
    fn search_both_ways() {
        let mut e = editor("ab\ncd\nab");
        keys(&mut e, "/ab\n");
        assert_eq!(e.cur.0, 2);
        keys(&mut e, "n");
        assert_eq!(e.cur.0, 0);
        keys(&mut e, "N");
        assert_eq!(e.cur.0, 2);
    }

    #[test]
    fn odd_places_do_not_crash() {
        let commands = "h j k l w b e 0 ^ $ G gg % { } x X D J p P u . ~ dw db de dd d$ d0 \
                        diw di( da\" dj dk >> << yy n N * fz tz ; , 9999j 9999x vjd Vkd";
        for text in ["", "\n\n", "a", "   ", "(\n", "\"", "日本 語\n\tx"] {
            let mut e = editor(text);
            for command in commands.split_whitespace() {
                keys(&mut e, command);
                keys(&mut e, "¤");
                assert!(e.cur.0 < e.buf.lines.len(), "{text:?} {command}");
                assert!(e.cur.1 <= e.buf.lines[e.cur.0].len(), "{text:?} {command}");
            }
        }
    }

    #[test]
    fn several_cursors() {
        let mut e = editor("one\ntwo\nsix");
        e.handle(Key::AltDown);
        e.handle(Key::AltDown);
        keys(&mut e, "i- ¤");
        assert_eq!(e.buf.text(), "- one\n- two\n- six");
        assert!(e.column.is_some(), "the first Esc only leaves insert mode");
        keys(&mut e, "0x");
        assert_eq!(e.buf.text(), " one\n two\n six");
        keys(&mut e, "r>a=¤¤");
        assert_eq!(e.buf.text(), ">=one\n>=two\n>=six");
        assert!(e.column.is_none());
        keys(&mut e, "u");
        assert_eq!(e.buf.text(), ">one\n>two\n>six"); // one step per insert
    }

    #[test]
    fn a_cursor_on_each_selected_line() {
        assert_eq!(after("  a\n    b\n  c", "VjjI//¤"), "  //a\n  //  b\n  //c");
        assert_eq!(after("a\nbbb", "VjA;¤"), "a  ;\nbbb;");
    }

    #[test]
    fn paste_and_tab_at_every_cursor() {
        let mut e = editor("a\nb");
        e.clipboard = "> ".into();
        e.handle(Key::AltDown);
        e.handle(Key::Ctrl('v'));
        assert_eq!(e.buf.text(), "> a\n> b");
        keys(&mut e, "i");
        e.handle(Key::Tab);
        assert_eq!(e.buf.text(), ">   a\n>   b");
    }

    #[test]
    fn completion_works_with_vi_and_several_cursors() {
        let mut e = editor("alphabet\n\n");
        keys(&mut e, "jial");
        assert!(e.menu.is_some(), "suggestions appear while inserting");
        e.handle(Key::Tab);
        assert_eq!(e.buf.text(), "alphabet\nalphabet\n");
        keys(&mut e, "¤j.");
        assert_eq!(e.buf.text(), "alphabet\nalphabet\nalphabet");

        let mut e = editor("alphabet\n\n");
        keys(&mut e, "j");
        e.handle(Key::AltDown);
        keys(&mut e, "ial");
        e.handle(Key::Tab);
        assert_eq!(e.buf.text(), "alphabet\nalphabet\nalphabet");
    }

    #[test]
    fn other_controls_in_visual_mode() {
        assert_eq!(after("abc", "vl("), "(ab)c");
        let mut e = editor("ab\ncd");
        keys(&mut e, "Vj");
        e.handle(Key::Tab);
        assert_eq!(e.buf.text(), "    ab\n    cd");
        e.handle(Key::BackTab);
        e.handle(Key::Comment);
        assert_eq!(e.buf.text(), "// ab\n// cd");
        e.handle(Key::Ctrl('x'));
        assert!(e.vi.mode == Mode::Normal, "cutting ends visual mode");
        // Redo while text is selected must not leave the selection off the end.
        keys(&mut e, "u");
        keys(&mut e, "Gv");
        keys(&mut e, "§r");
        assert!(e.anchor.is_none() && e.vi.mode == Mode::Normal);
        keys(&mut e, "v");
        e.handle(Key::Ctrl('c'));
        assert!(e.vi.mode == Mode::Normal);
    }

    #[test]
    fn off_by_default() {
        let mut e = editor("");
        e.config = Config::default();
        keys(&mut e, "dd");
        assert_eq!(e.buf.text(), "dd");
    }
}
