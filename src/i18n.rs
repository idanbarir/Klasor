//! Interface text. Every language is one file in `locales/`; to add one, copy
//! `en.json`, translate the values and add a line to `LANGS`.
//! A file in ~/.config/klasor/languages is one more language, or changes one
//! that is there, so that a translation can be tried without building Klasor.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::OnceLock;

const LANGS: &[(&str, &str, &str)] = &[
    ("en", include_str!("../locales/en.json"), include_str!("../locales/guide/en.txt")),
    ("he", include_str!("../locales/he.json"), include_str!("../locales/guide/he.txt")),
    ("ar", include_str!("../locales/ar.json"), include_str!("../locales/guide/ar.txt")),
];

type Table = HashMap<String, String>;
pub struct Lang {
    pub code: String,
    text: Table,
    guide: &'static str,
}
pub fn langs() -> &'static [Lang] {
    static T: OnceLock<Vec<Lang>> = OnceLock::new();
    T.get_or_init(|| {
        let mut v = built_in();
        if !cfg!(test) {
            for (code, text) in theirs() {
                match v.iter_mut().find(|l| l.code == code) {
                    Some(l) => l.text.extend(text),
                    None => v.push(Lang { code, text, guide: LANGS[0].2 }),
                }
            }
        }
        for l in v.iter_mut().filter(|l| l.text.get("rtl").is_some_and(|r| r == "yes")) {
            l.text.values_mut().for_each(|t| if turned(t) { t.insert(0, '\u{200f}') });
        }
        v
    })
}
/// Would this sentence be laid out from the left, because of the name or the
/// key it begins with? Short texts are left alone: they can become names.
fn turned(t: &str) -> bool {
    let first = t.chars().find(|c| c.is_alphabetic());
    first.is_some_and(|c| c.is_ascii()) && !t.starts_with('{') && t.chars().any(|c| ('\u{590}'..='\u{8ff}').contains(&c)) && (t.ends_with('.') || t.chars().count() > 40)
}
fn built_in() -> Vec<Lang> {
    LANGS.iter().map(|(c, t, g)| Lang { code: c.to_string(), text: serde_json::from_str(t).expect(c), guide: g }).collect()
}
/// The user's own files: xx.json, by name.
fn theirs() -> Vec<(String, Table)> {
    let Ok(d) = std::fs::read_dir(gtk::glib::user_config_dir().join("klasor/languages")) else { return vec![] };
    let mut v: Vec<_> = d.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect();
    v.sort();
    v.into_iter().filter_map(|p| {
        let t = std::fs::read_to_string(&p).map_err(|e| e.to_string()).and_then(|s| serde_json::from_str::<Table>(&s).map_err(|e| e.to_string()));
        t.inspect_err(|e| eprintln!("klasor: {}: {e}", p.display())).ok().map(|t| (p.file_stem().unwrap_or_default().to_string_lossy().into_owned(), t))
    }).collect()
}

thread_local!(static CUR: Cell<usize> = const { Cell::new(0) });

pub fn set(code: &str) {
    CUR.set(langs().iter().position(|l| l.code == code).unwrap_or(0));
}
/// The first language of the system that Klasor speaks.
pub fn of_system() -> &'static str {
    pick(gtk::glib::language_names().iter().map(|s| s.as_str()))
}
fn pick<'a>(names: impl Iterator<Item = &'a str>) -> &'static str {
    let short = |n: &str| n.split(['_', '.', '@']).next().unwrap_or_default().to_string();
    // "iw" is what Hebrew was called once
    names.map(short).find_map(|n| langs().iter().find(|l| l.code == if n == "iw" { "he" } else { &n })).map_or("en", |l| &l.code)
}
pub fn rtl() -> bool {
    tr("rtl") == "yes"
}
/// Text of `key` in a given language.
pub fn in_lang(i: usize, key: &str) -> &'static str {
    find(i, key).unwrap_or("?")
}
fn find(i: usize, key: &str) -> Option<&'static str> {
    let l = langs();
    l[i].text.get(key).or_else(|| l[0].text.get(key)).map(|s| s.as_str())
}
pub fn tr(key: &str) -> &'static str {
    in_lang(CUR.get(), key)
}
pub fn trn(key: &str, n: impl std::fmt::Display) -> String {
    tr(key).replace("{n}", &n.to_string())
}
/// One of the words in a list, such as the months.
pub fn word(key: &str, i: usize) -> &'static str {
    tr(key).split(", ").nth(i).unwrap_or("?")
}
/// "1 item" or "{n} items": `one` holds the singular text. A language may
/// have more: Arabic has forms for two and for a few.
pub fn count(one: &str, many: &str, n: usize) -> String {
    if n == 1 {
        return tr(one).into();
    }
    let more = match n {
        2 => "_two",
        0 => "_few",
        _ if (3..=10).contains(&(n % 100)) => "_few",
        _ => "",
    };
    // English has these too, but only so that translators are asked for them
    let own = langs()[CUR.get()].text.get(&format!("{many}{more}"));
    let t = own.map_or_else(|| tr(many), |s| s.as_str());
    t.replace("{n}", &crate::format::group(n))
}
/// The guide: headings, and what is said under each.
pub fn guide() -> Vec<(&'static str, Vec<String>)> {
    let own = |t: &str| if rtl() && turned(t) { format!("\u{200f}{t}") } else { t.into() };
    chapters(langs()[CUR.get()].guide).into_iter().map(|(h, t)| (h, t.into_iter().map(own).collect())).collect()
}
fn chapters(s: &'static str) -> Vec<(&'static str, Vec<&'static str>)> {
    s.strip_prefix("# ").unwrap_or(s).split("\n# ").filter_map(|c| c.split_once('\n')).map(|(h, t)| (h.trim(), t.split("\n\n").map(str::trim).filter(|p| !p.is_empty()).collect())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn languages_have_the_same_keys() {
        let all = langs();
        let en = &all[0].text;
        for l in all {
            // the others are translated by volunteers, bit by bit: what is
            // missing is shown in English
            for k in en.keys().filter(|k| l.code == "he" && !["_two", "_few"].iter().any(|s| k.ends_with(s))) {
                assert!(l.text.contains_key(k), "{} has no {k}", l.code);
            }
            for (k, v) in &l.text {
                // forms for a few may leave the number out
                let few = k.strip_suffix("_two").or_else(|| k.strip_suffix("_few"));
                let base = few.unwrap_or(k);
                assert!(en.contains_key(base), "{} {k}", l.code);
                assert!(k.ends_with("_two") || v.contains("{n}") == en[base].contains("{n}"), "{} {k}", l.code);
            }
            for (k, n) in [("months", 12), ("months_short", 12), ("weekdays", 7)] {
                assert!(l.text.get(k).is_none_or(|t| t.split(", ").count() == n), "{} {k}", l.code);
            }
            let c = chapters(l.guide);
            assert!(c.len() == chapters(all[0].guide).len() && c.iter().all(|c| !c.1.is_empty()), "{}", l.code);
        }
    }
    #[test]
    fn sentences_that_begin_with_a_latin_word() {
        assert!(turned("Ctrl+T פותח לשונית ו־Ctrl+W סוגר אותה.") && turned("«Klasor» לא משנה."));
        assert!(!turned("הכפתור של Klasor.") && !turned("Markdown") && !turned("Klasor ב־GitHub") && !turned("A sentence.") && !turned("{n} הוא חלק מ־Klasor."));
    }
    #[test]
    fn numbers_and_the_language_of_the_system() {
        set("ar");
        let n = |n| count("item1", "items", n);
        assert_eq!([n(1), n(2), n(3), n(10), n(11), n(103)], ["عنصر واحد", "عنصران", "3 عناصر", "10 عناصر", "11 عنصرًا", "103 عناصر"]);
        set("he");
        assert_eq!([n(1), n(2), n(3)], ["פריט אחד", "2 פריטים", "3 פריטים"]);
        set("en");
        let p = |v: &[&str]| pick(v.iter().copied());
        assert_eq!([p(&["ar_EG.UTF-8", "ar", "C"]), p(&["fr_FR", "fr", "he_IL"]), p(&["iw_IL"]), p(&["C"]), p(&["de"])], ["ar", "he", "he", "en", "en"]);
    }
}
