//! Painting the screen.

use super::*;

impl Editor {
    /// The time as the settings want it; empty when the clock is off.
    pub(super) fn clock_text(&self) -> String {
        match self.config.clock {
            24 => {
                let (hour, minute) = terminal::time();
                format!("{hour:02}:{minute:02}")
            }
            12 => terminal::clock(),
            _ => String::new(),
        }
    }

    pub(super) fn draw(&mut self) -> io::Result<()> {
        let (rows, cols, side, gutter) = self.update_layout();
        let height = self.layout.2;
        let text_w = cols.saturating_sub(side + gutter).max(1);
        if self.tree.selected < self.tree.top && self.follow {
            self.tree.top = self.tree.selected;
        }
        self.tree.top = self
            .tree
            .top
            .max((self.tree.selected + 1).saturating_sub(height));
        let cx = screen_x(&self.buf.lines[self.cur.0], self.cur.1);
        if self.follow {
            self.top = self
                .top
                .min(self.cur.0)
                .max((self.cur.0 + 1).saturating_sub(height));
        }
        self.left = self.left.min(cx).max((cx + 2).saturating_sub(text_w));

        let mut state = State::default();
        for line in &self.buf.lines[..self.top] {
            state = syntax::highlight(self.lang, line, state).1;
        }

        let mut out = String::from("\x1b[?25l\x1b[H");
        for y in 0..height {
            if side > 0 {
                self.draw_tree_row(&mut out, self.tree.top + y, side - 1);
            }
            let row = self.top + y;
            if let Some(line) = self.buf.lines.get(row) {
                state = self.draw_line(&mut out, row, line, state, gutter, text_w);
            } else {
                out.push_str("\x1b[90m~\x1b[0m");
            }
            out.push_str("\x1b[K\r\n");
        }

        let shown = short(&self.path, &self.home);
        let name: String = shown
            .display()
            .to_string()
            .chars()
            .filter(|c| !c.is_control())
            .collect();
        let status = format!(
            " {}{}{}  {:?}  Ln {}, Col {}",
            self.vi_label(),
            name,
            if self.buf.dirty() { " [+]" } else { "" },
            self.lang,
            self.cur.0 + 1,
            cx + 1
        );
        // The clock sits at the right end of the status bar.
        let clock = self.clock_text();
        let clock = if clock.is_empty() {
            clock
        } else {
            format!(" {clock} ")
        };
        let room = cols.saturating_sub(clock.len());
        let status: String = status.chars().take(room).collect();
        let clock: String = clock.chars().take(cols).collect();
        let _ = write!(out, "\x1b[7m{status:<room$}{clock}\x1b[0m\r\n");
        let bottom = match (&self.naming, &self.opening, &self.search) {
            _ if self.asking.is_some() => {
                let ask = self.asking.as_ref().unwrap();
                ask.prompt(&self.home, self.has_unsaved_in(ask))
            }
            _ if self.shell.line.is_some() => self.shell_prompt(),
            _ if self.vi.command.is_some() => {
                format!(":{}", self.vi.command.as_deref().unwrap_or_default())
            }
            (Some(n), _, _) => n.prompt(&self.home),
            (_, Some(typed), _) => format!("Open folder: {typed}"),
            (_, _, Some(q)) => format!("Find: {q}"),
            _ => self.message.clone(),
        };
        let bottom: Vec<char> = bottom.chars().filter(|c| !c.is_control()).collect();
        let room = cols.saturating_sub(1);
        // A long prompt shows its end, where the typing is; a message its start.
        let skip = if self.prompting() {
            bottom.len().saturating_sub(room)
        } else {
            0
        };
        let bottom = &bottom[skip..bottom.len().min(skip + room)];
        out.extend(bottom);
        out.push_str("\x1b[K");
        if self.menu.is_some() {
            self.draw_menu(
                &mut out,
                self.cur.0.saturating_sub(self.top),
                side + gutter + cx - self.left,
                height,
                cols,
            );
        }
        match &self.search {
            None if self.prompting() => {
                let x = screen_x(bottom, bottom.len()) + 1;
                let _ = write!(out, "\x1b[{};{}H\x1b[?25h", rows, x.min(cols));
            }
            None if self.in_tree => {}
            Some(q) => {
                let x = 7 + screen_x(&q.chars().collect::<Vec<_>>(), q.chars().count());
                let _ = write!(out, "\x1b[{};{}H\x1b[?25h", rows, x.min(cols));
            }
            None if self.cur.0 < self.top || self.cur.0 >= self.top + height => {}
            None => {
                let _ = write!(
                    out,
                    "\x1b[{};{}H\x1b[?25h",
                    self.cur.0 - self.top + 1,
                    side + gutter + cx - self.left + 1
                );
            }
        }
        // Vi mode: a block cursor, except while inserting or typing a command.
        if self.config.vi_mode {
            let bar = self.prompting() || self.vi_label().starts_with("INSERT");
            out.push_str(if bar { "\x1b[6 q" } else { "\x1b[2 q" });
        }
        let mut so = io::stdout().lock();
        so.write_all(out.as_bytes())?;
        so.flush()
    }

    pub(super) fn draw_line(
        &self,
        out: &mut String,
        row: usize,
        line: &[char],
        state: State,
        gutter: usize,
        text_w: usize,
    ) -> State {
        let current = row == self.cur.0 && !self.in_tree;
        let selection = self.selection();
        let selected =
            |col: usize| selection.is_some_and(|(a, b)| (row, col) >= a && (row, col) < b);
        // Screen column of an extra cursor on this row.
        let extra = self
            .column
            .filter(|&(first, _)| {
                row != self.cur.0 && row >= first.min(self.cur.0) && row <= first.max(self.cur.0)
            })
            .map(|c| c.1);
        let highlight = current && selection.is_none() && self.config.line_highlight;
        let base = if highlight {
            self.config.line_background.as_str()
        } else {
            ""
        };
        let selection_bg = self.config.selection_background.as_str();
        // Lines the last build complained about get a red number.
        let failed = self
            .errors
            .iter()
            .any(|e| e.row == row && same_file(&e.file, &self.path));
        let number = match (failed, current) {
            (true, _) => "\x1b[1;97;41m",
            (false, true) => "\x1b[1;37m",
            (false, false) => "\x1b[90m",
        };
        let _ = write!(
            out,
            "{base}{number}{:>w$} \x1b[0m{base}",
            row + 1,
            w = gutter - 1
        );

        let (kinds, next) = syntax::highlight(self.lang, line, state);
        let (mut x, mut last) = (0, (Kind::Normal, base));
        let end = self.left + text_w;
        for (col, (&c, &k)) in line.iter().zip(&kinds).enumerate() {
            let w = width(c, x);
            if x >= end {
                break;
            }
            if x + w > self.left {
                let bg = if extra.is_some_and(|e| e >= x && e < x + w) {
                    "\x1b[7m"
                } else if selected(col) {
                    selection_bg
                } else {
                    base
                };
                if (k, bg) != last {
                    out.push_str(&self.config.color(k));
                    out.push_str(bg);
                    last = (k, bg);
                }
                if c == '\t' || x < self.left || x + w > end {
                    let visible = (x + w).min(end) - x.max(self.left);
                    out.extend(std::iter::repeat_n(' ', visible));
                } else {
                    // Never send control characters from a file to the terminal.
                    out.push(if c.is_control() { '?' } else { c });
                }
            }
            x += w;
        }
        // After the text: extra cursors, a selected line break, the line highlight.
        out.push_str("\x1b[0m");
        let mut at = x.max(self.left);
        while at < end {
            let bg = if extra == Some(at) {
                "\x1b[7m"
            } else if at == x && selected(line.len()) {
                selection_bg
            } else {
                base
            };
            if bg.is_empty() && extra.is_none_or(|e| e < at) {
                break;
            }
            let _ = write!(out, "{bg} \x1b[0m");
            at += 1;
        }
        next
    }

    pub(super) fn draw_tree_row(&self, out: &mut String, i: usize, w: usize) {
        let mut text = String::new();
        let mut x = 0;
        if let Some(e) = self.tree.rows.get(i) {
            let mark = match (e.is_dir, self.tree.is_open(&e.path)) {
                (false, _) => "  ",
                (true, false) => "+ ",
                (true, true) => "- ",
            };
            let label = format!("{}{mark}{}", "  ".repeat(e.depth), e.name);
            for c in label.chars().map(|c| if c.is_control() { '?' } else { c }) {
                if x + width(c, x) > w {
                    break;
                }
                x += width(c, x);
                text.push(c);
            }
        }
        let style = if i == self.tree.selected && self.in_tree {
            "\x1b[7m"
        } else if i == self.tree.selected {
            "\x1b[1m"
        } else {
            ""
        };
        let _ = write!(
            out,
            "{style}{text}{:pad$}\x1b[0m\x1b[90m│\x1b[0m",
            "",
            pad = w - x
        );
    }

    pub(super) fn draw_menu(
        &self,
        out: &mut String,
        row: usize,
        col: usize,
        height: usize,
        cols: usize,
    ) {
        let Some(menu) = &self.menu else { return };
        let count = menu.shown.len().min(8).min(height);
        let first = (menu.selected + 1).saturating_sub(count);
        let labels: Vec<&str> = (first..first + count)
            .map(|i| menu.item(i).label.as_str())
            .collect();
        let w = labels
            .iter()
            .map(|l| l.chars().count())
            .max()
            .unwrap_or(0)
            .clamp(10, 40)
            .min(cols.saturating_sub(2));
        // Below the cursor if it fits, otherwise above.
        let y = if row + count < height {
            row + 1
        } else {
            row.saturating_sub(count)
        };
        let x = col.min(cols.saturating_sub(w + 2));
        for (i, label) in labels.iter().enumerate() {
            let text: String = label.chars().filter(|c| !c.is_control()).take(w).collect();
            let style = if first + i == menu.selected {
                "\x1b[30;46m"
            } else {
                "\x1b[37;100m"
            };
            let _ = write!(
                out,
                "\x1b[{};{}H{style} {text:<w$} \x1b[0m",
                y + i + 1,
                x + 1
            );
        }
    }
}
