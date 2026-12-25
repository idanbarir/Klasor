//! Reading folders. Everything here runs on worker threads and only reads.

use crate::{format, pack};
use gtk::glib;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// What only some columns show.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct More {
    /// 0 where the drive does not keep it.
    pub created: i64,
    pub accessed: i64,
    pub uid: u32,
    /// 0 for what is not a file on this computer.
    pub mode: u32,
}
#[derive(Clone, Debug)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub is_link: bool,
    /// The folder of a vault.
    pub vault: bool,
    pub size: u64,
    pub mtime: i64,
    pub more: More,
    /// When it was last opened, in the list of recent files.
    pub used: Option<i64>,
    /// Folder it was found in, for search results.
    pub found_in: Option<String>,
    /// The words in it that were looked for.
    pub hit: Option<Arc<crate::find::Hit>>,
    /// Only nearly what was looked for.
    pub near: bool,
    pub key: glib::FilenameCollationKey,
    /// Its tags, as they are written on it.
    pub tags: Vec<String>,
    /// The heading it stands under, when the list is grouped.
    pub group: Option<(i64, String)>,
}
impl Entry {
    pub fn same(&self, o: &Entry) -> bool {
        self.path == o.path && self.size == o.size && self.mtime == o.mtime && self.used == o.used && self.more == o.more && self.is_dir == o.is_dir && self.vault == o.vault && self.group == o.group && self.found_in == o.found_in && self.hit == o.hit && self.near == o.near && self.tags == o.tags
    }
    /// What it is, for people; the name of a text.
    pub fn kind(&self) -> &'static str {
        if self.vault { "k_vault" } else if self.is_dir { "k_folder" } else { format::kind(&self.ext()).key }
    }
    pub fn ext(&self) -> String {
        if self.is_dir { String::new() } else { format::ext(&self.name) }
    }
    /// The time that lists show and sort by.
    pub fn when(&self) -> i64 {
        self.used.unwrap_or(self.mtime)
    }
    /// The time that a sorted list goes by: of the column, if it is a time.
    fn time(&self, sort: &str) -> i64 {
        match sort {
            "created" => self.more.created,
            "accessed" => self.more.accessed,
            _ => self.when(),
        }
    }
    pub fn hidden(&self) -> bool {
        self.name.starts_with('.')
    }
    fn stat(&mut self) {
        // follows links, so a link to a folder opens as a folder
        if let Ok(m) = std::fs::metadata(&self.path).or_else(|_| std::fs::symlink_metadata(&self.path)) {
            self.is_dir = m.is_dir();
            self.vault = self.is_dir && (crate::vault::is(&self.path) || crate::vault::is_top(&self.path));
            self.size = if m.is_dir() { 0 } else { m.len() };
            self.mtime = m.mtime();
            let created = m.created().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64);
            self.more = More { created, accessed: m.atime(), uid: m.uid(), mode: m.mode() };
        }
        self.tags = crate::tags::read(&self.path, self.is_link);
    }
    /// Something inside an archive; `file` is the archive.
    fn packed(file: &Path, i: &pack::Item) -> Entry {
        let name = i.path.file_name().map_or(String::new(), |s| s.to_string_lossy().into_owned());
        Entry { key: glib::FilenameCollationKey::from(name.as_str()), name, path: file.join(&i.path), is_dir: i.what == pack::What::Dir, is_link: matches!(i.what, pack::What::Link(_)), vault: false, size: i.size, mtime: i.mtime, more: More::default(), used: None, found_in: None, hit: None, near: false, tags: vec![], group: None }
    }
    pub fn new(path: PathBuf) -> Entry {
        if let Some(i) = pack::recall(&path) {
            return Entry { path, ..Entry::packed(Path::new(""), &i) };
        }
        let name = path.file_name().map_or("/".into(), |s| s.to_string_lossy().into_owned());
        let is_link = path.is_symlink();
        let mut e = Entry { key: glib::FilenameCollationKey::from(name.as_str()), name, path, is_dir: false, is_link, vault: false, size: 0, mtime: 0, more: More::default(), used: None, found_in: None, hit: None, near: false, tags: vec![], group: None };
        e.stat();
        e
    }
}

#[derive(Debug)]
pub enum Loaded {
    /// Names only: the folder is slow, so show what is known already.
    Names(Vec<Entry>),
    Full(Vec<Entry>),
    Denied,
    Gone,
    /// An archive that cannot be read.
    Broken,
}

pub fn load(dir: &Path, stop: &AtomicBool, send: impl Fn(Loaded)) {
    let rd = match std::fs::read_dir(dir) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => return send(Loaded::Denied),
        Err(_) => {
            return send(match pack::split(dir) {
                Some((file, inner)) => match pack::list(&file, stop) {
                    Ok(l) => Loaded::Full(once(l.iter().filter(|i| i.path.parent() == Some(&inner))).map(|i| Entry::packed(&file, i)).collect()),
                    Err(crate::ops::Fault::Stopped) => return,
                    Err(_) => Loaded::Broken,
                },
                None => Loaded::Gone,
            })
        }
    };
    let mut v = Vec::new();
    for d in rd.flatten() {
        let name = d.file_name().to_string_lossy().into_owned();
        let t = d.file_type().ok();
        v.push(Entry { key: glib::FilenameCollationKey::from(name.as_str()), name, path: d.path(), vault: false, is_dir: t.is_some_and(|t| t.is_dir()), is_link: t.is_some_and(|t| t.is_symlink()), size: 0, mtime: 0, more: More::default(), used: None, found_in: None, hit: None, near: false, tags: vec![], group: None });
    }
    let (start, mut early) = (Instant::now(), false);
    for i in 0..v.len() {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        if !early && start.elapsed() > Duration::from_millis(150) {
            early = true;
            send(Loaded::Names(v.clone()));
        }
        v[i].stat();
    }
    crate::tags::save();
    send(Loaded::Full(v));
}

/// The recent files that still exist, of those whose name contains `q`.
pub fn recent(list: Vec<(PathBuf, i64)>, q: &str, near: bool, stop: &AtomicBool, send: impl Fn(Loaded)) {
    let has = matcher(q, near);
    let (mut v, start, mut early) = (vec![], Instant::now(), false);
    for (p, at) in list {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        let Some(near) = p.file_name().and_then(|n| has(&n.to_string_lossy())).filter(|_| p.is_file()) else { continue };
        let mut e = Entry::new(p);
        e.near = near;
        e.used = Some(at);
        e.found_in = e.path.parent().map(crate::system::title);
        v.push(e);
        if !early && start.elapsed() > Duration::from_millis(150) {
            early = true;
            send(Loaded::Names(v.clone()));
        }
    }
    send(Loaded::Full(v));
}
/// Files with all these tags that still exist, of those whose name contains
/// `q`; below one folder, or from anywhere.
#[allow(clippy::too_many_arguments)]
pub fn tagged(known: &crate::tags::Known, names: &[String], under: Option<&Path>, q: &str, near: bool, stop: &AtomicBool, send: impl Fn(Loaded)) {
    let has = matcher(q, near);
    let (mut v, start, mut early) = (vec![], Instant::now(), false);
    for p in known.files(names, under) {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        let Some(near) = p.file_name().and_then(|n| has(&n.to_string_lossy())).filter(|_| crate::ops::exists(&p)) else { continue };
        let mut e = Entry::new(p);
        e.near = near;
        // the file knows better than the index
        if !names.iter().all(|n| known.has(&e.tags, n)) {
            continue;
        }
        e.found_in = e.path.parent().map(crate::system::title);
        v.push(e);
        if !early && start.elapsed() > Duration::from_millis(150) {
            early = true;
            send(Loaded::Names(v.clone()));
        }
    }
    crate::tags::save();
    send(Loaded::Full(v));
}
/// Does a name contain this, exactly or nearly? None if it does not. Vowel
/// points and accents make no difference, nor does the order of the words.
fn matcher(q: &str, near: bool) -> impl Fn(&str) -> Option<bool> {
    let (q, plain, terms) = (q.to_lowercase(), crate::find::fold(q), crate::find::Terms::new(q));
    move |n| {
        if n.to_lowercase().contains(&q) {
            return Some(false);
        }
        let f = crate::find::fold(n);
        if !plain.trim().is_empty() && f.contains(plain.trim()) || terms.has(&f) {
            return Some(false);
        }
        (near && terms.near(&f, false, false, 1).is_some()).then_some(true)
    }
}

/// Of several items with one name, the last, as when they are unpacked.
fn once<'a>(l: impl Iterator<Item = &'a pack::Item>) -> impl Iterator<Item = &'a pack::Item> {
    let mut m = std::collections::BTreeMap::new();
    l.for_each(|i| { m.insert(&i.path, i); });
    m.into_values()
}

pub const MAX_FOUND: usize = 5000;
/// Of what is only nearly the same, more would be of no use.
pub const MAX_NEAR: usize = 300;
/// Looks for names containing `q` under `dir`, sending results in batches.
pub fn search(dir: &Path, q: &str, hidden: bool, near: bool, stop: &AtomicBool, send: impl Fn(Vec<Entry>)) {
    let has = matcher(q, near);
    if let Some((file, inner)) = pack::split(dir) {
        let Ok(l) = pack::list(&file, stop) else { return };
        let hits = l.iter().filter(|i| i.path != inner && i.path.starts_with(&inner) && i.path.file_name().is_some_and(|n| {
            let n = n.to_string_lossy();
            (hidden || !n.starts_with('.')) && has(&n).is_some()
        }));
        return send(once(hits).take(MAX_FOUND).map(|i| {
            let mut e = Entry::packed(&file, i);
            e.found_in = e.path.parent().and_then(|p| p.file_name()).map(|s| s.to_string_lossy().into_owned());
            e.near = has(&e.name) == Some(true);
            e
        }).collect());
    }
    let (mut todo, mut batch, mut n, mut alike, mut last) = (std::collections::VecDeque::from([dir.to_path_buf()]), vec![], 0, 0, Instant::now());
    while let Some(d) = todo.pop_front() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for f in rd.flatten() {
            if stop.load(Ordering::Relaxed) || n >= MAX_FOUND {
                return send(batch);
            }
            let name = f.file_name().to_string_lossy().into_owned();
            if !hidden && name.starts_with('.') {
                continue;
            }
            // links are not followed: they can lead round in circles
            if f.file_type().is_ok_and(|t| t.is_dir()) {
                todo.push_back(f.path());
            }
            if let Some(near) = has(&name).filter(|near| !near || alike < MAX_NEAR) {
                let mut e = Entry::new(f.path());
                e.near = near;
                e.found_in = Some(d.file_name().map_or("/".into(), |s| s.to_string_lossy().into_owned()));
                batch.push(e);
                *(if near { &mut alike } else { &mut n }) += 1;
            }
        }
        if !batch.is_empty() && last.elapsed() > Duration::from_millis(120) {
            send(std::mem::take(&mut batch));
            last = Instant::now();
        }
    }
    send(batch);
}

/// Gives every entry its heading. Days run from the newest, unless the list
/// itself is sorted from the oldest; types go by name.
pub fn group(v: &mut [Entry], by: &str, sort: &str, desc: bool, dirs_first: bool, now: i64) {
    let mut kinds: Vec<&'static str> = vec![];
    let kind = |e: &Entry| crate::i18n::tr(e.kind());
    if by == "type" {
        kinds = v.iter().map(kind).collect();
        kinds.sort_by_key(|k| (dirs_first && *k != crate::i18n::tr("k_folder"), *k));
        kinds.dedup();
    }
    for e in v {
        e.group = match by {
            "day" => {
                let (n, t) = format::day_group(e.time(sort), now);
                Some((if matches!(sort, "modified" | "created" | "accessed") && !desc { n } else { -n }, t))
            }
            "type" => {
                let k = kind(e);
                Some((kinds.iter().position(|x| *x == k).unwrap() as i64, k.into()))
            }
            _ => None,
        };
    }
}
/// Puts what was only nearly found last, under a heading of its own. Says
/// how many there are.
pub fn near_last(v: &mut [Entry]) -> usize {
    let n = v.iter().filter(|e| e.near).count();
    if n > 0 {
        for e in v {
            if e.near {
                e.group = Some((i64::MAX, crate::i18n::tr("near").into()));
            } else if e.group.is_none() {
                e.group = Some((i64::MIN, crate::i18n::tr("near_not").into()));
            }
        }
    }
    n
}
pub fn sort(v: &mut [Entry], by: &str, desc: bool, dirs_first: bool) {
    let known = crate::tags::known();
    // for whole folders the kind text only matters by name, so extension order is enough
    v.sort_by(|a, b| {
        let first = if dirs_first { b.is_dir.cmp(&a.is_dir) } else { std::cmp::Ordering::Equal };
        let o = match by {
            "modified" | "created" | "accessed" => a.time(by).cmp(&b.time(by)),
            "extension" => a.ext().cmp(&b.ext()),
            "location" => a.path.parent().cmp(&b.path.parent()),
            "owner" => crate::system::owner(a.more.uid).cmp(&crate::system::owner(b.more.uid)),
            "permissions" => (a.more.mode & 0o777).cmp(&(b.more.mode & 0o777)),
            "size" => a.size.cmp(&b.size),
            // those that have any come first, in the order of the tags
            "tags" => {
                let k = |e: &Entry| crate::config::get(|c| c.tags.iter().enumerate().filter(|(_, t)| known.has(&e.tags, &t.name)).map(|x| x.0).collect::<Vec<_>>());
                let (x, y) = (k(a), k(b));
                x.is_empty().cmp(&y.is_empty()).then(x.cmp(&y))
            }
            "type" => {
                let k = |e: &Entry| crate::i18n::tr(e.kind());
                k(a).cmp(k(b)).then_with(|| a.ext().cmp(&b.ext()))
            }
            _ => a.key.cmp(&b.key),
        };
        let head = |e: &Entry| e.group.as_ref().map(|g| g.0);
        head(a).cmp(&head(b)).then(first).then(if desc { o.reverse() } else { o }).then_with(|| a.key.cmp(&b.key))
    });
}

pub fn count(dir: &Path, hidden: bool) -> Option<usize> {
    if let Some((file, inner)) = pack::split(dir) {
        let l = pack::list(&file, &AtomicBool::new(false)).ok()?;
        return Some(once(l.iter().filter(|i| i.path.parent() == Some(&inner))).filter(|i| hidden || !i.path.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.'))).count());
    }
    Some(std::fs::read_dir(dir).ok()?.flatten().filter(|f| hidden || !f.file_name().to_string_lossy().starts_with('.')).count())
}
/// Size and number of files below a folder; `None` when stopped.
pub fn tree_size(dir: &Path, stop: &AtomicBool) -> Option<(u64, usize)> {
    tree_size_told(dir, stop, &|| {})
}
/// The same, and tells of each thing it comes by.
pub fn tree_size_told(dir: &Path, stop: &AtomicBool, seen: &dyn Fn()) -> Option<(u64, usize)> {
    if let Some((file, inner)) = pack::split(dir) {
        let l = pack::list(&file, stop).ok()?;
        return Some(once(l.iter().filter(|i| i.what == pack::What::File && i.path.starts_with(&inner))).fold((0, 0), |(s, n), i| (s + i.size, n + 1)));
    }
    let (mut todo, mut size, mut n) = (vec![dir.to_path_buf()], 0, 0);
    while let Some(d) = todo.pop() {
        // many empty folders can wait here, too
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        for f in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            if stop.load(Ordering::Relaxed) {
                return None;
            }
            seen();
            match f.file_type() {
                Ok(t) if t.is_dir() => todo.push(f.path()),
                Ok(t) if t.is_file() => {
                    size += f.metadata().map_or(0, |m| m.len());
                    n += 1;
                }
                _ => {}
            }
        }
    }
    Some((size, n))
}
pub type Stop = Arc<AtomicBool>;

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    fn names(v: &[Entry]) -> Vec<&str> {
        v.iter().map(|e| e.name.as_str()).collect()
    }
    fn all(d: &Path) -> Vec<Entry> {
        let out = std::cell::RefCell::new(vec![]);
        load(d, &AtomicBool::new(false), |l| if let Loaded::Full(v) = l { *out.borrow_mut() = v });
        out.into_inner()
    }
    #[test]
    fn loads_and_sorts() {
        let t = tempfile::tempdir().unwrap();
        for (n, s) in [("img10.txt", 5), ("img9.txt", 50), ("א.txt", 1)] {
            fs::write(t.path().join(n), vec![0; s]).unwrap();
        }
        fs::create_dir(t.path().join("zz")).unwrap();
        std::os::unix::fs::symlink(t.path().join("zz"), t.path().join("link")).unwrap();
        std::os::unix::fs::symlink("/nowhere", t.path().join("broken")).unwrap();
        let mut v = all(t.path());
        assert_eq!(v.len(), 6);
        sort(&mut v, "name", false, true);
        assert_eq!(&names(&v)[..2], ["link", "zz"]);
        assert!(v[0].is_dir && v[0].is_link);
        let n = names(&v);
        assert!(n.iter().position(|x| *x == "img9.txt") < n.iter().position(|x| *x == "img10.txt"));
        sort(&mut v, "size", true, true);
        assert_eq!(v[2].name, "img9.txt");
        assert_eq!(v[0].name, "link", "folders stay first when reversed");
    }
    #[test]
    fn sorts_by_the_other_columns() {
        let t = tempfile::tempdir().unwrap();
        for (n, at) in [("b.txt", 5000), ("a.zip", 9000)] {
            fs::write(t.path().join(n), n).unwrap();
            let f = fs::File::open(t.path().join(n)).unwrap();
            f.set_times(fs::FileTimes::new().set_accessed(std::time::UNIX_EPOCH + Duration::from_secs(at))).unwrap();
        }
        let mut v = all(t.path());
        assert!(v.iter().all(|e| e.more.mode & 0o400 != 0 && e.more.accessed >= 5000));
        sort(&mut v, "accessed", false, true);
        assert_eq!(names(&v), ["b.txt", "a.zip"]);
        sort(&mut v, "extension", true, true);
        assert_eq!(names(&v), ["a.zip", "b.txt"]);
        group(&mut v, "day", "accessed", true, true, 9000);
        assert_eq!(v[0].group.as_ref().unwrap().1, "Today");
        assert_eq!(format::mode(0o754), "rwxr-xr--");
    }
    #[test]
    fn sorts_by_tags() {
        let tag: Vec<String> = crate::config::get(|c| c.tags.iter().take(3).map(|t| t.name.clone()).collect());
        let e = |n: &str, t: &[usize]| Entry { tags: t.iter().map(|i| tag[*i].clone()).collect(), ..Entry::new(PathBuf::from("/x").join(n)) };
        let mut v = vec![e("none", &[]), e("third", &[2]), e("both", &[1, 0]), e("first", &[0]), Entry { tags: vec!["unknown".into()], ..e("also none", &[]) }];
        sort(&mut v, "tags", false, true);
        assert_eq!(names(&v), ["first", "both", "third", "also none", "none"]);
    }
    #[test]
    fn grouping_keeps_the_order_inside() {
        let t = tempfile::tempdir().unwrap();
        for n in ["b.txt", "a.txt", "z.jpg", "c.pdf"] {
            fs::write(t.path().join(n), n).unwrap();
        }
        fs::create_dir(t.path().join("m")).unwrap();
        let mut v = all(t.path());
        group(&mut v, "type", "name", false, true, 0);
        sort(&mut v, "name", false, true);
        assert_eq!(names(&v), ["m", "z.jpg", "c.pdf", "a.txt", "b.txt"]);
        assert_eq!(v[1].group.as_ref().unwrap().1, "Image");
        sort(&mut v, "name", true, true);
        assert_eq!(names(&v)[3..], ["b.txt", "a.txt"]);
        group(&mut v, "none", "name", false, true, 0);
        assert!(v[0].group.is_none());
        // folders among the files
        sort(&mut v, "name", false, false);
        assert_eq!(names(&v), ["a.txt", "b.txt", "c.pdf", "m", "z.jpg"]);
    }
    #[test]
    fn recent_files_go_by_their_last_use() {
        let t = tempfile::tempdir().unwrap();
        for n in ["old.txt", "מכתב.txt", "new.txt"] {
            fs::write(t.path().join(n), n).unwrap();
        }
        let day = 86400;
        let list = |names: &[(&str, i64)]| names.iter().map(|(n, d)| (t.path().join(n), d * day + 40000)).collect::<Vec<_>>();
        let run = |q: &str| {
            let o = std::cell::RefCell::new(vec![]);
            recent(list(&[("gone.txt", 9), ("old.txt", 3), ("new.txt", 8), ("מכתב.txt", 8), ("", 8)]), q, false, &AtomicBool::new(false), |l| if let Loaded::Full(v) = l { *o.borrow_mut() = v });
            o.into_inner()
        };
        let mut v = run("");
        assert_eq!(v.len(), 3, "neither what is gone nor folders");
        group(&mut v, "day", "modified", true, true, 9 * day + 40000);
        sort(&mut v, "modified", true, true);
        assert_eq!(v[2].name, "old.txt");
        assert_eq!(v[0].group.as_ref().unwrap().1, "Yesterday");
        assert_eq!(v[0].found_in.as_deref(), t.path().file_name().and_then(|n| n.to_str()));
        assert_eq!(names(&run("מִכְתָּב")), ["מכתב.txt"]);
    }
    #[test]
    fn similar_names_come_last() {
        let t = tempfile::tempdir().unwrap();
        for n in ["הַשֻּׁלְחָן.txt", "שולחן ישן.txt", "ישן - שולחן.txt", "שולחו.txt", "אחר.txt"] {
            fs::write(t.path().join(n), n).unwrap();
        }
        let go = |q: &str, near: bool| {
            let v = std::cell::RefCell::new(vec![]);
            search(t.path(), q, false, near, &AtomicBool::new(false), |b| v.borrow_mut().extend(b));
            let mut v = v.into_inner();
            let n = near_last(&mut v);
            sort(&mut v, "name", false, true);
            (v.iter().map(|e| e.name.clone()).collect::<Vec<_>>(), n)
        };
        let (v, n) = go("שולחן", true);
        assert_eq!((v.len(), n), (4, 2));
        assert!(v[..2].iter().all(|n| n.contains("שולחן")), "{v:?}");
        assert_eq!(go("שולחן", false).0.len(), 2);
        // the words in any order are found, not only similar
        assert_eq!(go("שולחן ישן", true), (vec!["ישן - שולחן.txt".into(), "שולחן ישן.txt".into()], 0));
    }
    #[test]
    fn missing_and_search() {
        let t = tempfile::tempdir().unwrap();
        load(&t.path().join("x"), &AtomicBool::new(false), |l| assert!(matches!(l, Loaded::Gone)));
        fs::create_dir_all(t.path().join("a/b/.c")).unwrap();
        fs::write(t.path().join("a/b/Report.PDF"), "x").unwrap();
        fs::write(t.path().join("a/b/.c/report2"), "x").unwrap();
        std::os::unix::fs::symlink(t.path(), t.path().join("a/loop")).unwrap();
        let run = |h| {
            let o = std::cell::RefCell::new(vec![]);
            search(t.path(), "report", h, false, &AtomicBool::new(false), |b| o.borrow_mut().extend(b));
            o.into_inner()
        };
        assert_eq!(names(&run(false)), ["Report.PDF"]);
        assert_eq!(run(false)[0].found_in.as_deref(), Some("b"));
        assert_eq!(run(true).len(), 2);
        assert_eq!(tree_size(t.path(), &AtomicBool::new(false)), Some((2, 2)));
    }
}
