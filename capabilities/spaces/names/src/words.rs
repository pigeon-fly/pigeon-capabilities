//! The word lists a lent name is made of (design.md, "`spaces.names`: the names").
//!
//! Two lists: a first word of how something feels, looks or sounds (`rough`, `soft`, `blue`),
//! and a second of foods, objects, weather and kinds of place (`pear`, `jar`, `fog`). A name
//! is one of each, `rough-pear`; a zone close to full gets a second first word,
//! `soft-blue-pear` (open question 20). The lists live in `words/` beside the crate and are
//! built in; changing them is a minor release and never changes a name already given, since
//! a name is kept in the records, not derived again.

use std::collections::BTreeSet;

use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::codes;
use crate::reserved::{HOMOPHONES, is_reserved};

/// The shortest word.
pub const MIN_WORD: usize = 3;
/// The longest word.
pub const MAX_WORD: usize = 5;
/// The longest two-word name: `MAX_WORD`, a hyphen, `MAX_WORD`.
pub const MAX_TWO: usize = 2 * MAX_WORD + 1;
/// The longest three-word name.
pub const MAX_THREE: usize = 3 * MAX_WORD + 2;
/// Letter runs that read as another letter (`rn` as `m`, `vv` as `w`): never in a word.
pub const CONFUSABLE: &[&str] = &["rn", "vv"];

const FIRST: &str = include_str!("../words/first.txt");
const SECOND: &str = include_str!("../words/second.txt");
const REFUSED: &str = include_str!("../words/refused.txt");

/// The lists a name is drawn from, and the pairs refused as common compounds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Words {
    pub first: Vec<String>,
    pub second: Vec<String>,
    /// `first-second` pairs that are common compounds or phrases (`hot-dog`, `blue-sky`).
    #[serde(default)]
    pub refused: Vec<String>,
}

fn lines(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_owned)
        .collect()
}

impl Words {
    /// The built-in lists (`words/first.txt`, `words/second.txt`, `words/refused.txt`).
    pub fn builtin() -> Self {
        Words {
            first: lines(FIRST),
            second: lines(SECOND),
            refused: lines(REFUSED),
        }
    }

    /// How many two-word names there are.
    pub fn two_word_names(&self) -> usize {
        self.first.len().saturating_mul(self.second.len())
    }

    /// Whether `label` is a refused compound. A three-word name is refused when its last two
    /// words are.
    pub fn is_refused(&self, label: &str) -> bool {
        let tail = if label.matches('-').count() == 2 {
            label.split_once('-').map_or(label, |(_, rest)| rest)
        } else {
            label
        };
        self.refused.iter().any(|r| r == label || r == tail)
    }

    /// Whether `label` is made of these words: `first-second` or `first-first-second`.
    pub fn made_of(&self, label: &str) -> bool {
        let parts: Vec<&str> = label.split('-').collect();
        let first = |w: &str| self.first.iter().any(|f| f == w);
        let second = |w: &str| self.second.iter().any(|s| s == w);
        match parts.as_slice() {
            [a, b] => first(a) && second(b),
            [a, b, c] => a != b && first(a) && first(b) && second(c),
            _ => false,
        }
    }

    /// Every problem with the lists: a word that is not three to five lowercase letters,
    /// holds a confusable run, is listed twice or in both lists, is reserved or sounds like a
    /// reserved label; a refused pair not made of the lists' words.
    pub fn check(&self) -> Problems {
        let mut out = Problems::new();
        let mut seen = BTreeSet::new();
        for (list, words) in [("first", &self.first), ("second", &self.second)] {
            if words.is_empty() {
                out.push(
                    Problem::error(codes::WORDS, format!("the {list} list is empty")).at_path(list),
                );
            }
            for (i, w) in words.iter().enumerate() {
                let at = format!("{list}.{i}");
                let why = if !(MIN_WORD..=MAX_WORD).contains(&w.len()) {
                    Some("is not three to five letters".to_owned())
                } else if !w.bytes().all(|b| b.is_ascii_lowercase()) {
                    Some("is not lowercase letters only".to_owned())
                } else if let Some(c) = CONFUSABLE.iter().find(|c| w.contains(*c)) {
                    Some(format!("holds `{c}`, which reads as another letter"))
                } else if is_reserved(w) || HOMOPHONES.contains(&w.as_str()) {
                    Some("is or sounds like a reserved label".to_owned())
                } else if !seen.insert(w.as_str()) {
                    Some("is listed twice".to_owned())
                } else {
                    None
                };
                if let Some(why) = why {
                    out.push(
                        Problem::error(codes::WORDS, format!("`{w}` {why}"))
                            .at_path(at)
                            .with("word", w.as_str()),
                    );
                }
            }
        }
        for (i, r) in self.refused.iter().enumerate() {
            let fits = r.split_once('-').is_some_and(|(a, b)| {
                !b.contains('-')
                    && (MIN_WORD..=MAX_WORD).contains(&a.len())
                    && (MIN_WORD..=MAX_WORD).contains(&b.len())
            });
            if !fits {
                out.push(
                    Problem::error(
                        codes::WORDS,
                        format!("`{r}` is not a pair of words, first-second"),
                    )
                    .at_path(format!("refused.{i}")),
                );
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_builtin_lists_check() {
        let w = Words::builtin();
        let problems = w.check();
        assert!(problems.is_empty(), "{problems}");
        assert!(w.first.len() >= 200, "{}", w.first.len());
        assert!(w.second.len() >= 150, "{}", w.second.len());
        assert!(w.two_word_names() > 30_000);
    }

    #[test]
    fn compounds_are_refused() {
        let w = Words::builtin();
        assert!(w.is_refused("short-bread"));
        assert!(w.is_refused("soft-short-bread"));
        assert!(!w.is_refused("rough-pear"));
        assert!(w.made_of("rough-pear"));
        assert!(w.made_of("soft-blue-pear"));
        assert!(!w.made_of("blue-blue-pear"));
        assert!(!w.made_of("pear-rough"));
    }

    #[test]
    fn a_bad_word_is_named() {
        let w = Words {
            first: vec!["barn".into(), "Soft".into(), "mail".into()],
            second: vec!["pear".into(), "pear".into(), "toolong".into()],
            refused: vec!["hot".into()],
        };
        let p = w.check();
        assert_eq!(p.len(), 6, "{p}");
    }
}
