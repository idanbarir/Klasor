//! Looking for words inside files. Letters are compared by what they say:
//! case, vowel points, accents, kinds of quotes and of hyphens make no
//! difference. Words that are nearly the same are found apart (`Terms::near`).

use crate::files::{Entry, MAX_FOUND, MAX_NEAR};
use crate::{doc, format, pdf};
use roxmltree::{Document, Node};
use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use unicode_normalization::char::{decompose_compatible, is_combining_mark};

/// What was found in a file: a few words around it, and where in them it is.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Hit {
    pub text: String,
    /// In bytes.
    pub marks: Vec<(u32, u32)>,
    /// In a PDF, counting from 1.
    pub page: u32,
}

struct Fold {
    out: String,
    space: bool,
    /// Gaps mean nothing here and are left out.
    loose: bool,
}
impl Fold {
    fn new() -> Fold {
        Fold { out: String::new(), space: true, loose: false }
    }
    fn push(&mut self, c: char) {
        if c.is_ascii_alphanumeric() {
            self.out.push(c.to_ascii_lowercase());
            self.space = false;
            return;
        }
        match c {
            // a hyphen parts words like a space does
            '-' | '\u{2010}'..='\u{2015}' | '\u{2212}' | '\u{5be}' => return self.gap(),
            // marks of direction, soft hyphens, and the stretching of Arabic words
            '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}' | '\u{640}' => return,
            c if c.is_whitespace() || c.is_control() => return self.gap(),
            _ => {}
        }
        let mut plain = String::new();
        decompose_compatible(c, |c| {
            if !is_combining_mark(c) {
                plain.extend(c.to_lowercase().filter(|c| !is_combining_mark(*c)));
            }
        });
        for c in plain.chars() {
            let c = match c {
                '"' | '\u{201c}'..='\u{201f}' | '«' | '»' | '\u{5f4}' => '"',
                '\'' | '\u{2018}'..='\u{201b}' | '`' | '´' | '\u{5f3}' => '\'',
                'ı' => 'i',
                'ى' => 'ي',
                'ٱ' => 'ا',
                c if c.is_whitespace() => {
                    self.gap();
                    continue;
                }
                c => c,
            };
            self.out.push(c);
            self.space = false;
        }
    }
    fn gap(&mut self) {
        if !self.space && !self.loose {
            self.out.push(' ');
            self.space = true;
        }
    }
}
pub fn fold(s: &str) -> String {
    let mut f = Fold::new();
    s.chars().for_each(|c| f.push(c));
    f.out
}

/// Folds letter by letter. `each` gets the letter, its number, its place, and
/// how long the folded text was before it.
///
/// pdftotext takes vowel points for the start of a new word, so that in a PDF
/// one pointed word comes out as several. The `broken` lines, those that have
/// points, are therefore folded without any gaps.
fn fold_each(raw: &str, broken: bool, mut each: impl FnMut(&Fold, usize, usize, char, usize) -> bool) -> Fold {
    let mut f = Fold::new();
    let (mut n, mut at) = (0, 0);
    for line in raw.split_inclusive('\n') {
        let loose = broken && line.chars().any(pointed);
        if f.loose && !loose {
            f.loose = false;
            f.gap();
        }
        f.loose = loose;
        for (i, c) in line.char_indices() {
            let from = f.out.len();
            f.push(c);
            if !each(&f, n, at + i, c, from) {
                return f;
            }
            n += 1;
        }
        at += line.len();
    }
    f
}
/// Hebrew points and accents, also in letters that have them built in.
fn pointed(c: char) -> bool {
    matches!(c, '\u{591}'..='\u{5bd}' | '\u{5bf}' | '\u{5c1}' | '\u{5c2}' | '\u{5c4}' | '\u{5c5}' | '\u{5c7}' | '\u{fb1d}'..='\u{fb1f}' | '\u{fb2a}'..='\u{fb4e}')
}
fn tight(s: &str) -> String {
    s.replace(' ', "")
}

/// What was asked for: words that must all be there, in any order; what is
/// between quotes stays together.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Terms {
    words: Vec<String>,
    /// For each word, what is like it; none for one that is taken literally.
    like: Vec<Option<Like>>,
    /// Show words that are nearly the same, too.
    loose: bool,
}
impl Terms {
    pub fn new(q: &str) -> Terms {
        let quote = |c: char| matches!(c, '"' | '\u{201c}'..='\u{201f}');
        let mut words = vec![];
        let mut rest = q.trim();
        while !rest.is_empty() {
            let first = rest.chars().next().unwrap();
            // a quote inside a word is part of it, as in Hebrew acronyms
            let end = if quote(first) {
                let r = &rest[first.len_utf8()..];
                r.char_indices().find(|(i, c)| quote(*c) && r[i + c.len_utf8()..].chars().next().is_none_or(|n| n.is_whitespace())).map(|(i, c)| {
                    words.push(r[..i].to_string());
                    first.len_utf8() + i + c.len_utf8()
                })
            } else {
                None
            };
            let end = end.unwrap_or_else(|| {
                let e = rest.find(char::is_whitespace).unwrap_or(rest.len());
                words.push(rest[..e].trim_start_matches(quote).to_string());
                e
            });
            rest = rest[end..].trim_start();
        }
        let mut words: Vec<String> = words.iter().map(|w| fold(w).trim().to_string()).filter(|w| !w.is_empty()).collect();
        words.dedup();
        Terms { like: words.iter().map(|w| Like::new(w)).collect(), words, loose: false }
    }
    /// The same words, as they were found in a file: exactly or nearly.
    pub fn as_found(&self, near: bool) -> Terms {
        Terms { loose: near, ..self.clone() }
    }
    pub fn none(&self) -> bool {
        self.words.is_empty()
    }
    /// Are all the words in this folded text?
    pub fn has(&self, text: &str) -> bool {
        !self.none() && self.words.iter().all(|w| text.contains(w.as_str()))
    }
    /// Where the words are in folded text: first where they stand together,
    /// if they do anywhere. None unless every word is there.
    /// In a `broken` text, words can also be there without the gaps between them.
    fn find(&self, text: &str, broken: bool, most: usize) -> Option<Vec<(usize, usize)>> {
        let places = |w: &str| -> Vec<(usize, usize)> {
            let of = |w: &str| text.match_indices(w).take(most).map(|(i, m)| (i, i + m.len())).collect::<Vec<_>>();
            let mut v = of(w);
            if broken && w.contains(' ') {
                v.extend(of(&tight(w)));
                v.sort_unstable();
            }
            v
        };
        let has = |w: &String| text.contains(w.as_str()) || broken && w.contains(' ') && text.contains(&tight(w));
        if self.none() || !self.words.iter().all(has) {
            return None;
        }
        let v = places(&self.words.join(" "));
        if !v.is_empty() {
            return Some(v);
        }
        Some(joined(self.words.iter().flat_map(|w| places(w)).collect()))
    }
    /// Like `find`, for words that are there with a letter wrong, or in the
    /// other spelling (שולחן, שלחן). In whole texts, with their many words, a
    /// `strict` look keeps out most of what only happens to be alike.
    pub fn near(&self, text: &str, broken: bool, strict: bool, most: usize) -> Option<Vec<(usize, usize)>> {
        let mut v: Vec<Vec<(usize, usize)>> = self.words.iter().map(|w| text.match_indices(w.as_str()).take(most).map(|(i, m)| (i, i + m.len())).collect()).collect();
        let todo: Vec<(usize, &Like)> = (0..v.len()).filter(|i| v[*i].is_empty()).map(|i| Some((i, self.like[i].as_ref()?))).collect::<Option<_>>()?;
        if todo.is_empty() {
            return None;
        }
        let mut c: Vec<char> = vec![];
        for t in text.split(|c: char| !c.is_alphanumeric() && !matches!(c, '"' | '\'')) {
            let t = t.trim_matches(['"', '\'']);
            if t.len() < 3 {
                continue;
            }
            let at = t.as_ptr() as usize - text.as_ptr() as usize;
            c.clear();
            c.extend(t.chars());
            let place = |i: usize| at + c[..i].iter().map(|c| c.len_utf8()).sum::<usize>();
            for (i, l) in &todo {
                if v[*i].len() < most {
                    if let Some((a, b)) = l.within(&c, broken, strict) {
                        v[*i].push((place(a), place(b)));
                    }
                }
            }
            if todo.iter().all(|(i, _)| v[*i].len() >= most) {
                break;
            }
        }
        (!v.iter().any(|v| v.is_empty())).then(|| joined(v.concat()))
    }
    /// The words in a text that is on show, as places counted in letters.
    pub fn spans(&self, raw: &str) -> Vec<(usize, usize)> {
        let t = fold(raw);
        self.find(&t, false, 2000).or_else(|| self.near(&t, false, true, 2000).filter(|_| self.loose)).map(|v| locate(raw, false, &v).into_iter().map(|x| x.0).collect()).unwrap_or_default()
    }
    /// How to write words that were found without their gaps.
    fn say(&self, found: &str) -> Option<String> {
        self.words.iter().cloned().chain([self.words.join(" ")]).find(|w| tight(w) == found).or_else(|| (!found.contains(' ')).then(|| found.to_string()))
    }
}
/// In order; one within or across another becomes one.
fn joined(mut v: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    v.sort_unstable();
    let mut out: Vec<(usize, usize)> = vec![];
    for (a, b) in v {
        match out.last_mut() {
            Some(l) if a < l.1 => l.1 = l.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out
}

/// A word, and how it is told that another is nearly the same.
#[derive(Clone, Debug, PartialEq)]
struct Like {
    word: Vec<char>,
    thin: Vec<char>,
}
fn hebrew(c: char) -> bool {
    matches!(c, 'א'..='ת')
}
/// Numbers of the letters that stay without the ו and י inside Hebrew words,
/// which full spelling adds and pointed text leaves out.
fn thin(w: &[char]) -> impl Iterator<Item = usize> + '_ {
    let inner = |i: usize| i > 0 && i + 1 < w.len() && hebrew(w[i - 1]) && hebrew(w[i + 1]);
    (0..w.len()).filter(move |&i| !(matches!(w[i], 'ו' | 'י') && inner(i)))
}
impl Like {
    /// Short words and numbers are like too many others.
    fn new(w: &str) -> Option<Like> {
        let word: Vec<char> = w.chars().collect();
        let fine = word.len() >= 4 && word.iter().all(|c| c.is_alphabetic() || matches!(c, '"' | '\''));
        fine.then(|| Like { thin: thin(&word).map(|i| word[i]).collect(), word })
    }
    /// Which part of the word `t` is like this one, if any.
    fn within(&self, t: &[char], broken: bool, strict: bool) -> Option<(usize, usize)> {
        let heb = hebrew(self.word[0]);
        if heb != hebrew(t[0]) && !broken {
            return None;
        }
        if heb && self.thin.len() >= 3 {
            // the short words that are written together with the next one
            let mut from = 0;
            loop {
                let rest = &t[from..];
                let mut left = thin(rest).map(|i| rest[i]);
                if self.thin.iter().all(|c| left.next() == Some(*c)) {
                    let more = left.count();
                    // an ending may follow, but not on a very short word
                    if more == 0 || more <= 3 && self.thin.len() > 3 {
                        return Some((from, t.len()));
                    }
                }
                if from == 2 || from + 3 >= t.len() || !"ומשהכלב".contains(t[from]) {
                    break;
                }
                from += 1;
            }
            // a pointed line of a PDF, all in one piece
            if broken && self.thin.len() > 3 && t.len() > self.word.len() + 5 {
                let keep: Vec<usize> = thin(t).collect();
                if let Some(w) = keep.windows(self.thin.len()).find(|w| w.iter().zip(&self.thin).all(|(i, c)| t[*i] == *c)) {
                    return Some((w[0], w[w.len() - 1] + 1));
                }
            }
        }
        let n = self.word.len();
        if strict && n < 5 {
            return None;
        }
        let most = if n >= 8 { 2 } else { 1 };
        let go = |from: usize| {
            let rest = &t[from..];
            // the first letter is seldom the wrong one
            let first = rest[0] == self.word[0] || !strict && n >= 6;
            (first && rest.len() + most >= n && rest.len() <= n + most + if strict { 0 } else { 3 } && slips(&self.word, rest, !strict) <= most).then_some((from, t.len()))
        };
        go(0).or_else(|| if heb && t.len() > 4 && "ומשהכלב".contains(t[0]) { go(1) } else { None })
    }
}
/// How many letters are wrong, missing, too many or swapped with the next, to
/// get from one word to the other, or to the beginning of it.
fn slips(a: &[char], b: &[char], begin: bool) -> usize {
    let mut old: Vec<usize> = vec![];
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut new = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            new[j] = (row[j - 1] + usize::from(a[i - 1] != b[j - 1])).min(row[j] + 1).min(new[j - 1] + 1);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                new[j] = new[j].min(old[j - 2] + 1);
            }
        }
        old = std::mem::replace(&mut row, new);
    }
    if begin { row.into_iter().min().unwrap() } else { row[b.len()] }
}
type Span = (usize, usize);
/// From places in the folded text to places in the text itself, in letters
/// and in bytes. The places go forward and do not overlap.
fn locate(raw: &str, broken: bool, v: &[Span]) -> Vec<(Span, Span)> {
    let mut out: Vec<(Span, Span)> = vec![];
    let mut open: Option<Span> = None;
    fold_each(raw, broken, |f, n, i, c, from| {
        // only lengths matter; the text itself is not needed again
        let to = f.out.len();
        let Some(s) = v.get(out.len()) else { return false };
        if to == from {
            return true;
        }
        if open.is_none() && to > s.0 {
            open = Some((n, i));
        }
        if let Some(o) = open.filter(|_| to >= s.1) {
            out.push(((o.0, n + 1), (o.1, i + c.len_utf8())));
            open = None;
        }
        out.len() < v.len()
    });
    out
}
fn hit(t: &Text, terms: &Terms, spans: &[Span], paged: bool) -> Hit {
    let raw = t.raw.as_str();
    let v = locate(raw, t.broken, spans);
    let Some(&(_, (a, b))) = v.first() else { return Hit::default() };
    let blank = |c: char| c.is_whitespace() || c.is_control();
    // a few words before, and more after
    let mut from = raw[..a].char_indices().rev().take(22).last().map_or(a, |x| x.0);
    if from > 0 {
        from = raw[from..a].char_indices().find(|x| blank(x.1)).map_or(from, |x| from + x.0);
    }
    let mut to = raw[b..].char_indices().nth(110).map_or(raw.len(), |x| b + x.0);
    if to < raw.len() {
        to = raw[b..to].char_indices().rev().find(|x| blank(x.1)).map_or(to, |x| b + x.0);
    }
    let mut h = Hit { page: if paged { 1 + raw[..a].matches('\u{c}').count() as u32 } else { 0 }, ..Hit::default() };
    if !raw[..from].trim().is_empty() {
        h.text.push('…');
    }
    // points that stand apart from their letters are only in the way
    let bare = t.broken && raw[from..to].chars().any(pointed);
    let (mut space, mut k, mut open) = (true, 0, None);
    let mut skip = 0;
    for (i, c) in raw[from..to].char_indices().map(|(i, c)| (from + i, c)) {
        if let (Some(s), Some(m)) = (open, v.get(k)) {
            if i >= m.1.1 {
                h.marks.push((s, h.text.len() as u32));
                open = None;
                k += 1;
            }
        }
        if i < skip || bare && is_combining_mark(c) {
            continue;
        }
        if let Some(m) = v.get(k).filter(|m| bare && open.is_none() && i >= m.1.0 && i < m.1.1) {
            // the word in one piece, as it was asked for
            if let Some(w) = terms.say(&t.fold[spans[k].0..spans[k].1]) {
                h.marks.push((h.text.len() as u32, (h.text.len() + w.len()) as u32));
                h.text.push_str(&w);
                (skip, space) = (m.1.1, false);
                k += 1;
                continue;
            }
        }
        if blank(c) {
            if !space {
                h.text.push(' ');
            }
            space = true;
        } else if !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') {
            space = false;
            if open.is_none() && v.get(k).is_some_and(|m| i >= m.1.0 && i < m.1.1) {
                open = Some(h.text.len() as u32);
            }
            h.text.push(c);
        }
    }
    if let Some(s) = open {
        h.marks.push((s, h.text.len() as u32));
    }
    if to < raw.len() && !raw[to..].trim().is_empty() {
        h.text.truncate(h.text.trim_end().len());
        h.text.push('…');
    }
    h
}

// ---- the text of a file ----

struct Text {
    raw: String,
    fold: String,
    /// Its pointed words may be in pieces.
    broken: bool,
}
impl Text {
    fn new(raw: String, broken: bool) -> Text {
        Text { fold: fold_each(&raw, broken, |_, _, _, _, _| true).out, raw, broken }
    }
}
/// Texts that were read lately, so that one more letter in the search does
/// not read everything again.
#[derive(Default)]
struct Kept {
    all: HashMap<PathBuf, (i64, i64, Option<Arc<Text>>)>,
    order: VecDeque<PathBuf>,
    bytes: usize,
}
const KEEP: usize = 48 << 20;
static KEPT: Mutex<Option<Kept>> = Mutex::new(None);

fn text(p: &Path, ext: &str, m: &std::fs::Metadata) -> Option<Arc<Text>> {
    let when = (m.mtime(), m.mtime_nsec());
    if let Some(x) = KEPT.lock().unwrap().get_or_insert_default().all.get(p).filter(|x| (x.0, x.1) == when) {
        return x.2.clone();
    }
    let t = std::panic::catch_unwind(|| extract(p, ext)).ok().flatten().map(|raw| Arc::new(Text::new(raw, ext == "pdf")));
    let size = |t: &Option<Arc<Text>>| t.as_ref().map_or(0, |t| t.raw.len() + t.fold.len()) + 200;
    let mut g = KEPT.lock().unwrap();
    let k = g.get_or_insert_default();
    if size(&t) < KEEP / 4 {
        k.bytes += size(&t);
        match k.all.insert(p.into(), (when.0, when.1, t.clone())) {
            Some(old) => k.bytes -= size(&old.2),
            None => k.order.push_back(p.into()),
        }
        while k.bytes > KEEP {
            let Some(old) = k.order.pop_front().and_then(|p| k.all.remove(&p)) else { break };
            k.bytes -= size(&old.2);
        }
    }
    t
}
/// Is it worth opening? The size guards against giants.
fn wanted(ext: &str, size: u64) -> bool {
    match ext {
        "pdf" => size < 1 << 30,
        "docx" | "docm" | "dotx" | "odt" | "ott" | "pptx" | "odp" | "xlsx" | "ods" | "epub" => size < 500 << 20,
        "fb2" | "svg" => size < 16 << 20,
        _ => match format::kind(ext).key {
            "k_text" | "k_code" | "k_web" => size < 16 << 20,
            "k_file" => size < 1 << 20,
            _ => false,
        },
    }
}
/// A small file can unpack into endless text. Enough of it to search in, and
/// enough reading to get there.
const MOST_TEXT: usize = 32 << 20;
const MOST_READ: u64 = 400 << 20;
fn extract(p: &Path, ext: &str) -> Option<String> {
    let parts = |want: &dyn Fn(&str) -> bool, read: &dyn Fn(&str, &mut String)| -> Option<String> {
        let mut z = zip::ZipArchive::new(std::fs::File::open(p).ok()?).ok()?;
        let mut names: Vec<String> = z.file_names().filter(|n| want(n)).map(Into::into).collect();
        // slide10 comes after slide9
        names.sort_by_key(|n| (n.len(), n.clone()));
        let (mut out, mut left) = (String::new(), MOST_READ);
        for n in names {
            if out.len() >= MOST_TEXT || left == 0 {
                break;
            }
            let mut s = String::new();
            let mut part = z.by_name(&n).ok()?.take(left.min(60 << 20));
            let whole = part.read_to_string(&mut s).is_ok();
            left -= left.min(60 << 20) - part.limit();
            if whole {
                read(&s, &mut out);
                out.push('\n');
            }
        }
        Some(out)
    };
    match ext {
        "pdf" => pdf::text(p).map(|t| marks_in_order(&t)),
        // the text itself comes first, then the notes
        "docx" | "docm" | "dotx" => {
            let mut all = parts(&|n| n == "word/document.xml", &office)?;
            all += &parts(&|n| n == "word/footnotes.xml" || n == "word/endnotes.xml", &office)?;
            Some(all)
        }
        "pptx" => parts(&|n| n.starts_with("ppt/slides/slide") || n.starts_with("ppt/notesSlides/notes"), &office),
        "xlsx" => {
            // some programs write the texts into the cells themselves
            let cells = |s: &str, o: &mut String| if s.contains("inlineStr") { office(s, o) };
            Some(parts(&|n| n.eq_ignore_ascii_case("xl/sharedStrings.xml"), &office)? + &parts(&|n| n.starts_with("xl/worksheets/sheet"), &cells)?)
        }
        "odt" | "ott" | "ods" | "odp" => parts(&|n| n == "content.xml", &open),
        "epub" => parts(&|n| n.ends_with("html") || n.ends_with(".htm"), &|s, o| o.push_str(&tags(s))),
        "html" | "htm" | "fb2" => doc::plain(p, 16 << 20).map(|t| tags(&t.0)),
        _ => doc::plain(p, 16 << 20).map(|t| t.0),
    }
}
/// In lines that run from the right, pdftotext gives the marks between words
/// in the order of the eye, left to right, between two invisible signs.
fn marks_in_order(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('\u{202a}') {
        out.push_str(&rest[..i]);
        rest = &rest[i + 3..];
        let end = rest.find('\u{202c}').unwrap_or(rest.len());
        let (run, after) = rest.split_at(end);
        if run.chars().any(char::is_alphanumeric) {
            out.push_str(run);
        } else {
            out.extend(run.chars().rev());
        }
        rest = after;
    }
    out.push_str(rest);
    out
}
/// Microsoft's formats keep all text in elements called `t`.
fn office(s: &str, out: &mut String) {
    xml(s, out, &["Fallback", "del", "moveFrom"], Some("t"))
}
fn open(s: &str, out: &mut String) {
    xml(s, out, &["tracked-changes", "automatic-styles", "font-face-decls", "scripts"], None)
}
fn xml(s: &str, out: &mut String, skip: &[&str], only: Option<&str>) {
    if let Ok(d) = Document::parse(s) {
        walk(d.root(), out, skip, only);
    }
}
fn walk(n: Node, out: &mut String, skip: &[&str], only: Option<&str>) {
    let name = n.tag_name().name();
    match name {
        t if skip.contains(&t) => return,
        "tab" | "br" | "cr" | "line-break" | "s" | "tc" | "table-cell" => out.push(' '),
        "noBreakHyphen" => out.push('-'),
        _ => {}
    }
    for c in n.children() {
        if !c.is_text() {
            walk(c, out, skip, only);
        } else if only.is_none_or(|o| o == name) {
            out.push_str(c.text().unwrap_or(""));
        }
    }
    if matches!(name, "p" | "h" | "si" | "is" | "table-row" | "tr") {
        out.push('\n');
    }
}
/// The text of a web page, without what is in angle brackets.
fn tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len() / 2);
    let mut rest = s;
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        if let Some(r) = rest.strip_prefix("<!--") {
            rest = r.find("-->").map_or("", |i| &r[i + 3..]);
            continue;
        }
        let name: String = rest[1..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '/').collect::<String>().to_ascii_lowercase();
        let Some(end) = rest.find('>') else { break };
        rest = &rest[end + 1..];
        if name == "script" || name == "style" {
            // what is in these is not for reading
            let close = format!("</{name}");
            rest = rest.as_bytes().windows(close.len()).position(|w| w.eq_ignore_ascii_case(close.as_bytes())).map_or("", |i| &rest[i..]);
        } else if !matches!(name.trim_matches('/'), "b" | "i" | "em" | "strong" | "span" | "a" | "u" | "sup" | "sub" | "font" | "small") {
            out.push('\n');
        }
    }
    out.push_str(rest);
    for (a, b) in [("&nbsp;", " "), ("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&#39;", "'"), ("&amp;", "&")] {
        if out.contains(a) {
            out = out.replace(a, b);
        }
    }
    out
}

// ---- the search ----

/// Reads what is under `dir` on a few threads and sends what has the words.
/// `seen` counts the files that were read. With `near`, files where the words
/// are nearly the same come too, marked as such.
#[allow(clippy::too_many_arguments)]
pub fn contents(dir: &Path, q: &str, hidden: bool, near: bool, stop: &Arc<AtomicBool>, seen: &Arc<AtomicU64>, send: impl Fn(Entry) + Send + Clone + 'static) {
    let terms = Arc::new(Terms::new(q));
    if terms.none() {
        return;
    }
    let (tx, rx) = async_channel::bounded::<(PathBuf, String, std::fs::Metadata)>(200);
    let (found, alike) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
    let threads: Vec<_> = (0..std::thread::available_parallelism().map_or(2, |n| n.get().clamp(2, 4)))
        .filter_map(|_| {
            let (rx, terms, stop, seen, found, alike, send) = (rx.clone(), terms.clone(), stop.clone(), seen.clone(), found.clone(), alike.clone(), send.clone());
            // deeply nested documents need a deep stack
            std::thread::Builder::new().stack_size(64 << 20).spawn(move || {
                while let Ok((p, ext, m)) = rx.recv_blocking() {
                    if stop.load(Relaxed) || found.load(Relaxed) >= MAX_FOUND as u64 {
                        return;
                    }
                    let t = text(&p, &ext, &m);
                    seen.fetch_add(1, Relaxed);
                    let Some(t) = t else { continue };
                    let exact = terms.find(&t.fold, t.broken, 20);
                    let close = exact.is_none();
                    let Some(v) = exact.or_else(|| terms.near(&t.fold, t.broken, true, 20).filter(|_| near && alike.load(Relaxed) < MAX_NEAR as u64)) else { continue };
                    let mut e = Entry::new(p);
                    e.near = close;
                    e.found_in = e.path.parent().map(|d| d.file_name().map_or("/".into(), |s| s.to_string_lossy().into_owned()));
                    e.hit = Some(Arc::new(hit(&t, &terms, &v, ext == "pdf")));
                    (if close { &alike } else { &found }).fetch_add(1, Relaxed);
                    send(e);
                }
            }).ok()
        })
        .collect();
    drop(rx);
    let mut todo = VecDeque::from([dir.to_path_buf()]);
    'all: while let Some(d) = todo.pop_front() {
        // these are not files on a drive
        if ["/proc", "/sys", "/dev", "/run"].iter().any(|x| d == Path::new(x)) {
            continue;
        }
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for f in rd.flatten() {
            if stop.load(Relaxed) {
                break 'all;
            }
            let name = f.file_name().to_string_lossy().into_owned();
            if !hidden && name.starts_with('.') {
                continue;
            }
            let Ok(m) = f.metadata() else { continue };
            if m.is_dir() {
                // what lies in a locked vault cannot be read
                if !crate::vault::is(&f.path()) {
                    todo.push_back(f.path());
                }
                continue;
            }
            let ext = format::ext(&name);
            // a file that takes no room on the disk is only in the cloud:
            // reading it would download it
            if !m.is_file() || m.len() == 0 || m.blocks() == 0 && m.len() > 4096 || !wanted(&ext, m.len()) {
                continue;
            }
            if tx.send_blocking((f.path(), ext, m)).is_err() {
                break 'all;
            }
        }
    }
    drop(tx);
    threads.into_iter().for_each(|t| drop(t.join()));
    // reading thousands of files leaves much memory that is free but kept
    // SAFETY: only gives unused memory back to the system.
    unsafe { libc::malloc_trim(0) };
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn texts_inside_the_cells() {
        use std::io::Write;
        let t = tempfile::NamedTempFile::new().unwrap();
        let mut z = zip::ZipWriter::new(t.reopen().unwrap());
        z.start_file("xl/worksheets/sheet1.xml", zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all("<w><c t=\"inlineStr\"><is><t>אחד</t></is></c><c><v>5</v></c><c t=\"inlineStr\"><is><t>שתיים</t></is></c></w>".as_bytes()).unwrap();
        z.finish().unwrap();
        assert_eq!(extract(t.path(), "xlsx").unwrap().split_whitespace().collect::<Vec<_>>(), ["אחד", "שתיים"]);
    }
    #[test]
    fn endless_text_ends() {
        use std::io::Write;
        let t = tempfile::NamedTempFile::new().unwrap();
        let mut z = zip::ZipWriter::new(t.reopen().unwrap());
        let much = "word ".repeat(200_000);
        for i in 0..50 {
            z.start_file(format!("{i}.html"), zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(if i == 0 { b"<p>first</p>" } else { much.as_bytes() }).unwrap();
        }
        z.finish().unwrap();
        assert!(t.path().metadata().unwrap().len() < 1 << 20);
        let s = extract(t.path(), "epub").unwrap();
        assert!(s.trim_start().starts_with("first") && (MOST_TEXT..MOST_TEXT + much.len() + 2).contains(&s.len()), "{}", s.len());
    }
    #[test]
    fn letters_by_what_they_say() {
        for (a, b) in [("São Tomé", "sao tome"), ("İstanbul IŞIK ışık", "istanbul isik isik"), ("שָׁלוֹם עֲלֵיכֶם", "שלום עליכם"), ("מזג־אוויר  \n מחר", "מזג אוויר מחר"), ("צה״ל ז׳בוטינסקי", "צה\"ל ז'בוטינסקי"), ("العَرَبِيَّة إلى أحمد", "العربية الي احمد"), ("ﬁnal", "final"), ("ﺳﻼم", "سلام"), ("a\u{202b}b", "ab")] {
            assert_eq!(fold(a), b, "{a}");
        }
    }
    #[test]
    fn words_and_phrases() {
        let w = |q: &str| Terms::new(q).words;
        assert_eq!(w("שיר \"אהבה ישנה\" צה\"ל"), ["שיר", "אהבה ישנה", "צה\"ל"]);
        assert_eq!(w("\"open"), ["open"]);
        assert_eq!(w(" - "), Vec::<String>::new());
        let has = |q: &str, t: &str| Terms::new(q).find(&fold(t), false, 9).is_some();
        assert!(has("ישנה אהבה", "אהבה גדולה וישנה"));
        assert!(!has("\"ישנה אהבה\"", "אהבה ישנה"));
        assert!(!has("ישנה חדשה", "אהבה ישנה"));
    }
    #[test]
    fn nearly_the_same() {
        let near = |q: &str, t: &str, strict: bool| {
            let t = fold(t);
            Terms::new(q).near(&t, false, strict, 9).map(|v| v.iter().map(|x| t[x.0..x.1].to_string()).collect::<Vec<_>>().join(" "))
        };
        let is = |s: &str| Some(s.to_string());
        // full and defective spelling, also with what is written before a word
        assert_eq!(near("שולחן", "על הַשֻּׁלְחָן הגדול", true), is("שלחן"));
        assert_eq!(near("שלחן", "ליד השולחנות", true), None);
        assert_eq!(near("תוכנית", "תכנית עבודה", true), is("תכנית"));
        assert_eq!(near("תכניות", "שבתוכניות", true), is("תוכניות"));
        assert_eq!(near("אימא", "אמא", true), is("אמא"));
        assert_eq!(near("אימא", "אמאית", true), None);
        // slips of the keyboard
        for (q, t) in [("חשבנוית", "חשבונית 2024.pdf"), ("invioce", "Invoices_March.pdf"), ("recieved", "received"), ("המסכמים", "המסמכים"), ("משכנתה", "משכנתא")] {
            assert!(near(q, t, false).is_some(), "{q}");
        }
        for (q, t) in [("2024", "2025"), ("report1", "report2"), ("חוזה", "תורה"), ("קול", "קל"), ("שלום", "מלחמה"), ("house", "mouse"), ("\"דוח שנתי\"", "דוח שנתו")] {
            assert_eq!(near(q, t, false), None, "{q}");
        }
        // every word must be there, and what is there exactly is no news
        assert_eq!(near("חשבנוית מרץ", "חשבונית אפריל", false), None);
        assert_eq!(near("חשבנוית מרץ", "מרץ חשבונית", false), is("מרץ חשבונית"));
        assert_eq!(near("חשבונית", "חשבונית", false), None);
        // only shown where the file was found that way
        assert!(Terms::new("שולחן").spans("שֻׁלְחָן").is_empty());
        assert_eq!(Terms::new("שולחן").as_found(true).spans("הַשֻּׁלְחָן"), [(2, 11)]);
    }
    #[test]
    fn places_in_the_text() {
        let raw = "שָׁלוֹם  עֲלֵיכֶם, שלום";
        let s = Terms::new("שלום עליכם").spans(raw);
        let c: Vec<char> = raw.chars().collect();
        assert_eq!(s.len(), 1);
        assert_eq!(fold(&c[s[0].0..s[0].1].iter().collect::<String>()), "שלום עליכם");
        let h = |raw: &str, q: &str| {
            let (t, q) = (Text::new(raw.into(), false), Terms::new(q));
            hit(&t, &q, &q.find(&t.fold, false, 20).unwrap(), true)
        };
        let long = format!("{}\nlast words\u{c}second page has the Word here{}", "before ".repeat(30), " after".repeat(60));
        let x = h(&long, "word here");
        assert_eq!((x.page, &x.text[x.marks[0].0 as usize..x.marks[0].1 as usize]), (2, "Word here"));
        assert!(x.text.starts_with("…") && x.text.ends_with("after…") && x.text.contains("second page") && x.text.chars().count() < 230, "{}", x.text);
        let x = h("one two one", "two one");
        assert_eq!((x.text.as_str(), x.marks), ("one two one", vec![(4, 11)]));
        let x = h("b and a and b", "a b");
        assert_eq!(x.marks, [(0, 1), (2, 3), (6, 7), (8, 9), (12, 13)]);
    }
    #[test]
    fn marks_in_pdf_lines() {
        assert_eq!(fold(&marks_in_order("\u{202b}כאן\u{202a} ,\u{202c}בעמוד\u{202a} 12 \u{202c}סוף\u{202a}.\u{202c}\u{202c}")), "כאן, בעמוד 12 סוף.");
    }
    /// As pdftotext gives a PDF that Chrome made.
    #[test]
    fn pointed_words_in_pieces() {
        let raw = "שורה בלי ניקוד\n\u{202b}ָה ִע יר ַה ְּל ָב ָנ ה ׁשֹוֶכ ֶנ ת ַע ל ְׂש ַפ ת ַה ָּי ם\u{202a}.\u{202c}\u{202c}\n\u{c}עוד שורה בלי ניקוד";
        let t = Text::new(marks_in_order(raw), true);
        let get = |q: &str| {
            let q = Terms::new(q);
            q.find(&t.fold, true, 20).map(|v| hit(&t, &q, &v, true))
        };
        for (q, page) in [("הלבנה", 1), ("העיר הלבנה", 1), ("\"העיר הלבנה\"", 1), ("הָעִיר", 1), ("שפת הים", 1), ("בלי ניקוד", 1), ("עוד שורה", 2)] {
            let h = get(q).unwrap_or_else(|| panic!("{q}"));
            assert_eq!((h.page, &h.text[h.marks[0].0 as usize..h.marks[0].1 as usize]), (page, fold(q).trim_matches('"')), "{h:?}");
        }
        // two words far apart, and lines without points keep their gaps
        assert_eq!(get("הים העיר").unwrap().marks.len(), 2);
        assert!(get("ילבנ").is_none() && get("בליניקוד").is_none() && get("\"הלבנה העיר\"").is_none());
        // the other spelling, in a line without gaps
        let q = Terms::new("העיר שוכנית");
        let v = q.near(&t.fold, true, true, 20).unwrap();
        let h = hit(&t, &q, &v, true);
        assert_eq!(h.marks.iter().map(|m| &h.text[m.0 as usize..m.1 as usize]).collect::<Vec<_>>(), ["העיר", "שוכנת"]);
        // only a PDF breaks words
        assert!(Terms::new("הלבנה").find(&Text::new(raw.into(), false).fold, false, 9).is_none());
    }
    #[test]
    fn whole_folders() {
        use std::io::Write;
        let t = tempfile::tempdir().unwrap();
        let zip = |n: &str, parts: &[(&str, &str)]| {
            let mut z = zip::ZipWriter::new(std::fs::File::create(t.path().join(n)).unwrap());
            for (n, b) in parts {
                z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
                z.write_all(b.as_bytes()).unwrap();
            }
            z.finish().unwrap();
        };
        let w = r#"xmlns:w="w""#;
        zip("notes.docx", &[("word/document.xml", &format!("<w:d {w}><w:p><w:r><w:t>no</w:t></w:r></w:p></w:d>")), ("word/footnotes.xml", &format!("<w:d {w}><w:p><w:r><w:t>הַנֶּע</w:t></w:r><w:r><w:t>לם כאן</w:t></w:r></w:p></w:d>"))]);
        zip("gone.docx", &[("word/document.xml", &format!("<w:d {w}><w:p><w:del><w:t>הנעלם</w:t></w:del></w:p></w:d>"))]);
        zip("a.odt", &[("content.xml", "<o xmlns:text='t'><text:p>איפה<text:s/>הנעלם</text:p></o>")]);
        zip("b.epub", &[("x/1.xhtml", "<!DOCTYPE html><html><style>הנעלם</style><p>ה<b>נעלם</b>&nbsp;כאן</p></html>")]);
        zip("bad.docx", &[("word/document.xml", "<<")]);
        std::fs::create_dir(t.path().join("in")).unwrap();
        std::fs::write(t.path().join("in/c.txt"), "איש\nהנעלם").unwrap();
        std::fs::write(t.path().join(".h.txt"), "הנעלם").unwrap();
        std::fs::write(t.path().join("d.bin"), b"\0\0").unwrap();
        let go = |q: &str, hidden: bool| {
            let v = Arc::new(Mutex::new(vec![]));
            let v2 = v.clone();
            contents(t.path(), q, hidden, false, &Arc::default(), &Arc::default(), move |e| v2.lock().unwrap().push(e.name));
            let mut v = v.lock().unwrap().clone();
            v.sort();
            v
        };
        for _ in 0..2 {
            assert_eq!(go("הנעלם", false), ["a.odt", "b.epub", "c.txt", "notes.docx"]);
        }
        assert_eq!(go("הנעלם כאן", true), ["b.epub", "notes.docx"]);
        assert_eq!(go("הנעלם", true).len(), 5);
        assert!(go("אין", false).is_empty() && go("-", false).is_empty());
    }
}
