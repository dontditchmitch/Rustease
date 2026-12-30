//! The completion menu, and the word-based fallback.

use std::collections::BTreeSet;

use crate::assist::lsp::Item;
use crate::text::buffer::Line;
use crate::text::syntax::{self, Lang};

pub fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Words already in the open files, plus the language's keywords.
pub fn words<'a>(files: impl Iterator<Item = &'a [Line]>, lang: Lang) -> Vec<Item> {
    let mut set: BTreeSet<String> = syntax::keywords(lang).map(str::to_string).collect();
    for lines in files {
        for line in lines {
            for w in line.split(|&c| !is_word(c)) {
                if w.len() > 2 && !w[0].is_ascii_digit() {
                    set.insert(w.iter().collect());
                }
            }
        }
    }
    set.into_iter()
        .map(|w| Item {
            label: w.clone(),
            insert: w.clone(),
            filter: w,
        })
        .collect()
}

/// How well `candidate` matches what was typed (lower is better). The first
/// letter must match; the rest only need to appear in order.
fn score(candidate: &str, typed: &str) -> Option<usize> {
    if candidate.starts_with(typed) {
        return Some(0);
    }
    let mut wanted = typed.chars().peekable();
    let mut rest = candidate.chars();
    if rest.next() != wanted.next() {
        return None;
    }
    let mut skipped = 0;
    for c in rest {
        match wanted.peek() {
            Some(&w) if w == c => {
                wanted.next();
            }
            Some(_) => skipped += 1,
            None => break,
        }
    }
    wanted.peek().is_none().then_some(1 + skipped)
}

pub struct Menu {
    items: Vec<Item>,
    pub shown: Vec<usize>, // indexes of the items that match what has been typed
    pub selected: usize,
    pub start: usize, // column where the word being completed begins
    pub auto: bool,   // appeared by itself, so Enter still means "new line"
}

impl Menu {
    pub fn new(items: Vec<Item>, start: usize, typed: &str, auto: bool) -> Self {
        let mut m = Menu {
            items,
            shown: Vec::new(),
            selected: 0,
            start,
            auto,
        };
        m.filter(typed);
        m
    }

    pub fn filter(&mut self, typed: &str) {
        let typed = typed.to_lowercase();
        let mut found: Vec<(usize, usize)> = (0..self.items.len())
            .filter_map(|i| {
                let f = self.items[i].filter.to_lowercase();
                score(&f, &typed).filter(|_| f != typed).map(|s| (s, i))
            })
            .collect();
        found.sort(); // best score first, then the original order
        self.shown = found.into_iter().map(|f| f.1).collect();
        self.selected = 0;
    }

    pub fn item(&self, i: usize) -> &Item {
        &self.items[self.shown[i]]
    }

    pub fn step(&mut self, delta: isize) {
        let n = self.shown.len() as isize;
        self.selected = (self.selected as isize + delta).rem_euclid(n.max(1)) as usize;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_matching() {
        let item = |w: &str| Item {
            label: w.into(),
            insert: w.into(),
            filter: w.into(),
        };
        let menu = Menu::new(
            vec![item("get_the_name"), item("target"), item("gtk")],
            0,
            "gt",
            false,
        );
        let shown: Vec<&str> = (0..menu.shown.len())
            .map(|i| menu.item(i).label.as_str())
            .collect();
        assert_eq!(shown, ["gtk", "get_the_name"]);
        assert_eq!(score("name", "am"), None);
    }
}
