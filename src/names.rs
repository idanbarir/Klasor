//! New names for many files at once: what they will be, before anything is
//! renamed.

use crate::format::split_ext;
use gtk::glib;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub enum How {
    Replace { find: String, with: String, case: bool },
    Add { before: String, after: String },
    /// Whole new names. Without {n} the number goes at the end.
    New { text: String },
}
pub struct Old<'a> {
    pub name: &'a str,
    pub is_dir: bool,
    pub mtime: i64,
    /// When a photo was taken, if it says so.
    pub taken: Option<i64>,
}
/// What can stand in the texts, and what it becomes.
pub const NUMBER: &str = "{n}";
pub const DATE: &str = "{date}";
pub const TAKEN: &str = "{taken}";
pub const TODAY: &str = "{today}";
pub const NAME: &str = "{name}";

fn day(d: Option<glib::DateTime>) -> String {
    d.and_then(|d| d.format("%Y-%m-%d").ok()).map(|s| s.into()).unwrap_or_default()
}
/// Replaces every occurrence; without `case`, whatever the letters' case.
fn swap(s: &str, find: &str, with: &str, case: bool) -> String {
    if find.is_empty() {
        return s.into();
    }
    if case {
        return s.replace(find, with);
    }
    let low = |c: char| c.to_lowercase().collect::<String>();
    let f: Vec<String> = find.chars().map(low).collect();
    let c: Vec<char> = s.chars().collect();
    let (mut out, mut i) = (String::new(), 0);
    while i < c.len() {
        if i + f.len() <= c.len() && c[i..i + f.len()].iter().zip(&f).all(|(a, b)| low(*a) == *b) {
            out.push_str(with);
            i += f.len();
        } else {
            out.push(c[i]);
            i += 1;
        }
    }
    out
}
/// The new names, in the same order. The ending of a file never changes.
pub fn plan(old: &[Old], how: &How, start: u32) -> Vec<String> {
    let width = (start as usize + old.len().saturating_sub(1)).to_string().len();
    let today = day(glib::DateTime::now_local().ok());
    old.iter()
        .enumerate()
        .map(|(i, o)| {
            let (stem, ext) = if o.is_dir { (o.name, "") } else { split_ext(o.name) };
            let fill = |t: &str| {
                // the old name goes in last, so that a {n} in it stays as it is
                t.replace(NUMBER, &format!("{:0width$}", start as usize + i)).replace(DATE, &day(glib::DateTime::from_unix_local(o.mtime).ok())).replace(TAKEN, &day(glib::DateTime::from_unix_local(o.taken.unwrap_or(o.mtime)).ok())).replace(TODAY, &today).replace(NAME, stem)
            };
            let new = match how {
                How::Replace { find, with, case } => swap(stem, find, with, *case),
                How::Add { before, after } => format!("{}{stem}{}", fill(before), fill(after)),
                How::New { text } if text.trim().is_empty() => stem.into(),
                How::New { text } if text.contains(NUMBER) || old.len() == 1 => fill(text),
                How::New { text } => fill(&format!("{} {NUMBER}", text.trim_end())),
            };
            let new = new.trim();
            if ext.is_empty() { new.into() } else { format!("{new}.{ext}") }
        })
        .collect()
}

/// Why a name cannot be given.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Clash {
    Bad,
    Taken,
    Twice,
}
/// What stands in the way of each new name. `taken` says whether a path is in
/// use; names that are given up by others in the list are free.
pub fn clashes(v: &[(PathBuf, String)], taken: impl Fn(&Path, &Path) -> bool) -> Vec<Option<Clash>> {
    let to: Vec<PathBuf> = v.iter().map(|(p, n)| p.with_file_name(n)).collect();
    let mut times: HashMap<&Path, u32> = HashMap::new();
    to.iter().for_each(|t| *times.entry(t).or_default() += 1);
    let leaving: HashSet<&Path> = v.iter().zip(&to).filter(|(v, t)| v.0 != **t).map(|(v, _)| v.0.as_path()).collect();
    v.iter()
        .zip(&to)
        .map(|((from, n), t)| match () {
            _ if !crate::ops::valid_name(n) => Some(Clash::Bad),
            _ if times[t.as_path()] > 1 => Some(Clash::Twice),
            _ if from != t && !leaving.contains(t.as_path()) && taken(from, t) => Some(Clash::Taken),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn go(names: &[&str], how: How) -> Vec<String> {
        plan(&names.iter().map(|n| Old { name: n, is_dir: !n.contains('.'), mtime: 1_700_000_000, taken: n.starts_with("IMG").then_some(1_600_000_000) }).collect::<Vec<_>>(), &how, 1)
    }
    #[test]
    fn replacing() {
        let r = |f: &str, w: &str, case| How::Replace { find: f.into(), with: w.into(), case };
        assert_eq!(go(&["Draft one.docx", "my draft DRAFT.docx"], r("draft", "final", false)), ["final one.docx", "my final final.docx"]);
        assert_eq!(go(&["Draft draft.docx"], r("draft", "x", true)), ["Draft x.docx"]);
        assert_eq!(go(&["טיוטה א.docx"], r("טיוטה ", "", false)), ["א.docx"]);
        // the ending is not part of the text
        assert_eq!(go(&["docx.docx"], r("docx", "a", false)), ["a.docx"]);
        assert_eq!(go(&["a.b"], r("", "x", false)), ["a.b"]);
        assert_eq!(go(&["İi.txt"], r("i", "x", false)), ["İx.txt"]);
    }
    #[test]
    fn adding_and_numbering() {
        assert_eq!(go(&["a.txt", "b"], How::Add { before: "{n} - ".into(), after: " {date}".into() }), ["1 - a 2023-11-15.txt", "2 - b 2023-11-15"].map(|s| s.replace("2023-11-15", &day(glib::DateTime::from_unix_local(1_700_000_000).ok()))));
        let d = |t| day(glib::DateTime::from_unix_local(t).ok());
        assert_eq!(go(&["IMG_1.jpg", "y.png"], How::New { text: "{taken} {n}".into() }), [format!("{} 1.jpg", d(1_600_000_000)), format!("{} 2.png", d(1_700_000_000))]);
        assert_eq!(go(&["x.jpg", "y.png"], How::New { text: "Lisboa".into() }), ["Lisboa 1.jpg", "Lisboa 2.png"]);
        assert_eq!(go(&["{n}.jpg", "y.png"], How::New { text: "{n} {name}".into() }), ["1 {n}.jpg", "2 y.png"]);
        let many: Vec<String> = (0..12).map(|i| format!("{i}.a")).collect();
        let n = go(&many.iter().map(|s| s.as_str()).collect::<Vec<_>>(), How::New { text: "p".into() });
        assert_eq!((n[0].as_str(), n[11].as_str()), ("p 01.a", "p 12.a"));
        assert_eq!(go(&["a.txt", "b.txt"], How::New { text: " ".into() }), ["a.txt", "b.txt"]);
    }
}
