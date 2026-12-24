//! The symbols a list or a folder can be given, and the search in them.
//! The drawings are Lucide's (see data/symbols/LICENSE).

use std::collections::HashMap;
use std::sync::OnceLock;

pub struct Symbol {
    pub name: &'static str,
    words: Vec<&'static str>,
    pub path: &'static str,
}
fn all() -> &'static [Symbol] {
    static ALL: OnceLock<Vec<Symbol>> = OnceLock::new();
    ALL.get_or_init(|| {
        include_str!("../data/symbols/lucide.txt")
            .lines()
            .filter_map(|l| {
                let mut f = l.split('\t');
                let (name, tags, path) = (f.next()?, f.next()?, f.next()?);
                Some(Symbol { name, words: tags.split([' ', ',', '-']).filter(|w| !w.is_empty()).collect(), path })
            })
            .collect()
    })
}
pub fn path(name: &str) -> Option<&'static str> {
    static BY: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    BY.get_or_init(|| all().iter().map(|s| (s.name, s.path)).collect()).get(name).copied()
}
/// Headings, each with the symbols shown under it before anything is typed.
pub fn groups() -> impl Iterator<Item = (&'static str, impl Iterator<Item = &'static str>)> {
    include_str!("../data/symbols/groups.txt").lines().filter_map(|l| l.split_once('\t')).map(|(g, n)| (g, n.split(' ')))
}
/// What to look for: for each word typed, itself or its English equivalents.
pub fn terms(q: &str) -> Vec<Vec<String>> {
    q.to_lowercase()
        .split_whitespace()
        .map(|w| {
            let mut v = vec![w.to_string()];
            if w.chars().any(|c| ('א'..='ת').contains(&c)) {
                for (he, en) in include_str!("../data/symbols/he.txt").lines().filter_map(|l| l.split_once('\t')) {
                    // from two letters on, the beginning of a word is enough
                    if he.split(' ').any(|h| h == w || w.chars().count() > 1 && h.starts_with(w)) {
                        v.extend(en.split(' ').map(String::from));
                    }
                }
            }
            v
        })
        .collect()
}
/// How well a name and its search words fit; lower is better.
pub fn rank(terms: &[Vec<String>], name: &str, words: &[&str]) -> Option<u32> {
    let one = |t: &str| {
        let mut parts = name.split(['-', '_', ' ']);
        if name == t {
            Some(0)
        } else if name.starts_with(t) {
            Some(1)
        } else if parts.any(|p| p.starts_with(t)) {
            Some(2)
        } else if words.contains(&t) {
            Some(3)
        } else if t.len() > 2 && words.iter().any(|w| w.starts_with(t)) {
            Some(4)
        } else {
            None
        }
    };
    terms.iter().map(|t| t.iter().filter_map(|t| one(t)).min()).sum()
}
pub fn search(terms: &[Vec<String>]) -> Vec<&'static str> {
    let mut v: Vec<_> = all().iter().filter_map(|s| Some((rank(terms, s.name, &s.words)?, s.name.len(), s.name))).collect();
    v.sort();
    v.into_iter().map(|x| x.2).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_symbol_can_be_drawn() {
        assert!(all().len() > 1400);
        for s in all() {
            assert!(gtk::gsk::Path::parse(s.path).is_ok_and(|p| !p.is_empty()), "{}", s.name);
        }
        for (g, n) in groups() {
            for n in n {
                assert!(path(n).is_some(), "{g}: {n}");
            }
        }
    }
    #[test]
    fn search_finds_in_both_languages() {
        let first = |q: &str| search(&terms(q)).into_iter().take(12).collect::<Vec<_>>();
        assert_eq!(first("book")[0], "book");
        assert!(first("ספר").contains(&"book"));
        assert!(first("ספרי").contains(&"library"));
        assert!(first("חשבונית").contains(&"receipt"));
        assert!(first("folder heart").contains(&"folder-heart"));
        assert!(first("qqqq").is_empty());
        for l in include_str!("../data/symbols/he.txt").lines() {
            let (he, _) = l.split_once('\t').unwrap();
            for w in he.split(' ') {
                assert!(!search(&terms(w)).is_empty(), "{w} finds nothing");
            }
        }
    }
}
