//! The completion menu, and the word-based fallback.

use std::collections::BTreeSet;

use crate::text::buffer::Line;
use crate::assist::lsp::Item;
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
    set.into_iter().map(|w| Item { label: w.clone(), insert: w.clone(), filter: w }).collect()
}

pub struct Menu {
    items: Vec<Item>,
    pub shown: Vec<usize>, // indexes of the items that match what has been typed
    pub selected: usize,
    pub start: usize, // column where the word being completed begins
}

impl Menu {
    pub fn new(items: Vec<Item>, start: usize, typed: &str) -> Self {
        let mut m = Menu { items, shown: Vec::new(), selected: 0, start };
        m.filter(typed);
        m
    }

    pub fn filter(&mut self, typed: &str) {
        let typed = typed.to_lowercase();
        self.shown = (0..self.items.len())
            .filter(|&i| {
                let f = self.items[i].filter.to_lowercase();
                f.starts_with(&typed) && f != typed
            })
            .collect();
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
