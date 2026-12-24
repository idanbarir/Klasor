//! Interface text. Every language is one file in `locales/`; to add one, copy
//! `en.json`, translate the values and add a line to `LANGS`.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::OnceLock;

pub struct Lang {
    pub code: &'static str,
    pub rtl: bool,
    json: &'static str,
}

pub const LANGS: &[Lang] = &[
    Lang { code: "en", rtl: false, json: include_str!("../locales/en.json") },
    Lang { code: "he", rtl: true, json: include_str!("../locales/he.json") },
];

type Table = HashMap<String, String>;
fn tables() -> &'static Vec<Table> {
    static T: OnceLock<Vec<Table>> = OnceLock::new();
    T.get_or_init(|| LANGS.iter().map(|l| serde_json::from_str(l.json).expect(l.code)).collect())
}

thread_local!(static CUR: Cell<usize> = const { Cell::new(0) });

pub fn set(code: &str) {
    CUR.set(LANGS.iter().position(|l| l.code == code).unwrap_or(0));
}
pub fn rtl() -> bool {
    LANGS[CUR.get()].rtl
}
/// Text of `key` in a given language.
pub fn in_lang(i: usize, key: &str) -> &'static str {
    tables()[i].get(key).or_else(|| tables()[0].get(key)).map_or("?", |s| s.as_str())
}
pub fn tr(key: &str) -> &'static str {
    in_lang(CUR.get(), key)
}
pub fn trn(key: &str, n: impl std::fmt::Display) -> String {
    tr(key).replace("{n}", &n.to_string())
}
/// "1 item" or "{n} items": `one` holds the singular text.
pub fn count(one: &str, many: &str, n: usize) -> String {
    if n == 1 { tr(one).into() } else { trn(many, crate::format::group(n)) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn languages_have_the_same_keys() {
        let t = tables();
        for (l, x) in LANGS.iter().zip(t) {
            let (mut a, mut b): (Vec<_>, Vec<_>) = (t[0].keys().collect(), x.keys().collect());
            a.sort();
            b.sort();
            assert_eq!(a, b, "{}", l.code);
            for (k, v) in x {
                assert_eq!(v.contains("{n}"), t[0][k].contains("{n}"), "{} {k}", l.code);
            }
        }
    }
}
