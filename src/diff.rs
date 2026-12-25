//! Compares two folders with everything inside them. Only reads.

use crate::files;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::OsString;
use std::fs::{File, Metadata};
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// In the order in which they are listed. "Left" is the first folder.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Is {
    OnlyLeft,
    OnlyRight,
    NewLeft,
    NewRight,
    /// Not the same, and the dates do not tell which is newer.
    Differ,
    /// One size, two dates, and reading them would fetch them from the cloud.
    Unread,
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Facts {
    pub dir: bool,
    /// Of a folder: of everything in it.
    pub size: u64,
    pub mtime: i64,
}
#[derive(Clone, PartialEq, Debug)]
pub struct Row {
    /// Path from either folder. A folder that is missing is one row.
    pub rel: PathBuf,
    /// Path from the second folder, where its drive needed another name.
    pub other: Option<PathBuf>,
    pub is: Is,
    pub left: Option<Facts>,
    pub right: Option<Facts>,
}
impl Row {
    /// Its path from the first folder (0) or from the second.
    pub fn at(&self, side: usize) -> &Path {
        self.other.as_deref().filter(|_| side == 1).unwrap_or(&self.rel)
    }
}
#[derive(Default, Debug)]
pub struct Found {
    pub rows: Vec<Row>,
    /// Files that are the same on both sides.
    pub same: usize,
    /// Folders that could not be read, on one side or both, so nothing is
    /// said about them.
    pub shut: Vec<PathBuf>,
}

/// `None` when stopped, or when one of the folders itself cannot be read.
pub fn compare(left: &Path, right: &Path, hidden: bool, stop: &AtomicBool, seen: &AtomicUsize) -> Option<Found> {
    let mut f = Found::default();
    // names that one of the drives does not take are different there
    let strict = crate::ops::is_strict(left) != crate::ops::is_strict(right);
    let mut todo = vec![(PathBuf::new(), PathBuf::new())];
    while let Some((d, d2)) = todo.pop() {
        let (Some(a), Some(b)) = (names(&left.join(&d), hidden), names(&right.join(&d2), hidden)) else {
            if d.as_os_str().is_empty() {
                return None;
            }
            f.shut.push(d);
            continue;
        };
        // the name on the other side, for one that is only on this side
        let odd = |v: &BTreeSet<OsString>, o: &BTreeSet<OsString>| -> HashMap<OsString, OsString> {
            let odd = v.iter().filter(|n| strict && !o.contains(*n)).filter_map(|n| Some((n, n.to_str().filter(|n| crate::ops::odd(n))?)));
            odd.map(|(n, t)| (OsString::from(crate::ops::tame(t)), n.clone())).filter(|(t, _)| o.contains(t) && !v.contains(t)).collect()
        };
        let mut pairs: HashMap<OsString, OsString> = odd(&a, &b).into_iter().map(|(t, n)| (n, t)).collect();
        pairs.extend(odd(&b, &a));
        let second: HashSet<OsString> = pairs.values().cloned().collect();
        for n in a.union(&b) {
            if stop.load(Ordering::Relaxed) {
                return None;
            }
            seen.fetch_add(1, Ordering::Relaxed);
            let mate = pairs.get(n);
            if !a.contains(n) && second.contains(n) {
                // comes with the one it belongs to
                continue;
            }
            let (rel, rel2) = (d.join(n), d2.join(mate.unwrap_or(n)));
            let (pa, pb) = (left.join(&rel), right.join(&rel2));
            // what has a name but no facts is not missing, it is unreadable
            let look = |p: &Path, there: bool| if there { p.symlink_metadata().map(Some) } else { Ok(None) };
            let (Ok(ma), Ok(mb)) = (look(&pa, a.contains(n)), look(&pb, mate.is_some() || b.contains(n))) else {
                f.shut.push(rel);
                continue;
            };
            let kind = |m: &Option<Metadata>| m.as_ref().is_none_or(|m| m.is_dir() || m.is_file() || m.is_symlink());
            if !kind(&ma) || !kind(&mb) {
                continue;
            }
            let is = match (&ma, &mb) {
                (Some(x), Some(y)) if x.is_dir() && y.is_dir() => {
                    todo.push((rel, rel2));
                    continue;
                }
                (Some(x), Some(y)) => match judge((&pa, x), (&pb, y), false, stop) {
                    Some(is) => is,
                    None => {
                        f.same += 1;
                        continue;
                    }
                },
                (Some(_), None) => Is::OnlyLeft,
                _ => Is::OnlyRight,
            };
            let facts = |p: &Path, m: Option<Metadata>| m.map(|m| Facts { dir: m.is_dir(), size: if m.is_dir() { files::tree_size_told(p, stop, &|| { seen.fetch_add(1, Ordering::Relaxed); }).map_or(0, |s| s.0) } else { m.len() }, mtime: m.mtime() });
            f.rows.push(Row { left: facts(&pa, ma), right: facts(&pb, mb), other: Some(rel2).filter(|r| *r != rel), rel, is });
        }
    }
    if stop.load(Ordering::Relaxed) {
        return None;
    }
    f.rows.sort_by(|a, b| (a.is, &a.rel).cmp(&(b.is, &b.rel)));
    Some(f)
}
fn names(d: &Path, hidden: bool) -> Option<BTreeSet<OsString>> {
    // half a list would make files look missing
    let all: Result<BTreeSet<OsString>, _> = std::fs::read_dir(d).ok()?.map(|e| e.map(|e| e.file_name())).collect();
    let mut all = all.ok()?;
    if !hidden {
        all.retain(|n| !n.to_string_lossy().starts_with('.'));
    }
    Some(all)
}

/// What it takes to put things into a folder that has some of them already.
#[derive(Default, Debug)]
pub struct Merge {
    /// Not there yet: what, and the folder it goes into.
    pub new: Vec<(PathBuf, PathBuf)>,
    /// There already, and just the same.
    pub same: Vec<PathBuf>,
    /// There is another by that name.
    pub clash: Vec<(PathBuf, PathBuf)>,
    pub bad: Vec<(PathBuf, std::io::Error)>,
}
/// Can these two be made one folder? Not with a link, or with a vault, whose
/// files only make sense together.
pub fn mergeable(from: &Path, to: &Path) -> bool {
    let dir = |p: &Path| p.symlink_metadata().is_ok_and(|m| m.is_dir()) && !crate::vault::is(p);
    dir(from) && dir(to) && !from.starts_with(to) && !to.starts_with(from)
}
/// Compares folder by folder; only reads. `land` tells where a thing would go.
pub fn merge(src: &[PathBuf], dir: &Path, land: impl Fn(&Path, &Path) -> Option<PathBuf>, stop: &AtomicBool) -> Merge {
    let mut m = Merge::default();
    let mut todo: Vec<(PathBuf, PathBuf)> = src.iter().rev().map(|p| (p.clone(), dir.into())).collect();
    while let Some((p, dir)) = todo.pop() {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let Some(t) = land(&p, &dir) else { continue };
        if t == p {
            // a second one beside itself
            m.new.push((p, dir));
            continue;
        }
        let (a, b) = match (p.symlink_metadata(), t.symlink_metadata()) {
            (Ok(a), Ok(b)) => (a, b),
            (Ok(_), Err(e)) if e.kind() == std::io::ErrorKind::NotFound => {
                m.new.push((p, dir));
                continue;
            }
            (Err(e), _) | (_, Err(e)) => {
                m.bad.push((p, e));
                continue;
            }
        };
        if mergeable(&p, &t) {
            match std::fs::read_dir(&p).and_then(|d| d.map(|e| e.map(|e| e.path())).collect::<Result<Vec<_>, _>>()) {
                Ok(v) => todo.extend(v.into_iter().map(|p| (p, t.clone()))),
                Err(e) => m.bad.push((p, e)),
            }
        } else if judge((&p, &a), (&t, &b), true, stop).is_none() {
            m.same.push(p);
        } else {
            m.clash.push((p, dir));
        }
    }
    m
}

/// How two things of one name differ; `None` if they do not.
/// With `sure`, something will be done on the strength of it, so the files are
/// read. Else one and the same time, to the last digit, says that one is a copy
/// of the other.
fn judge((pa, a): (&Path, &Metadata), (pb, b): (&Path, &Metadata), sure: bool, stop: &AtomicBool) -> Option<Is> {
    if a.is_symlink() && b.is_symlink() && std::fs::read_link(pa).ok() == std::fs::read_link(pb).ok() {
        return None;
    }
    if !a.is_file() || !b.is_file() {
        return Some(Is::Differ);
    }
    // USB sticks keep the time only to two seconds, which is no proof
    let near = (a.mtime() - b.mtime()).abs() <= 2;
    let one = (a.mtime(), a.mtime_nsec()) == (b.mtime(), b.mtime_nsec());
    if a.len() == b.len() {
        if a.len() == 0 || one && a.mtime_nsec() != 0 && !sure {
            return None;
        }
        // nothing of it is on this computer
        let far = |m: &Metadata| m.blocks() == 0 && m.len() > 4096;
        if far(a) || far(b) {
            if one && !sure {
                return None;
            }
            return Some(Is::Unread);
        }
        if equal(pa, pb, stop) {
            return None;
        }
    }
    Some(match a.mtime() - b.mtime() {
        _ if near => Is::Differ,
        d if d > 0 => Is::NewLeft,
        _ => Is::NewRight,
    })
}
/// Byte for byte. What cannot be read is not called equal.
fn equal(a: &Path, b: &Path, stop: &AtomicBool) -> bool {
    let (Ok(mut a), Ok(mut b)) = (File::open(a), File::open(b)) else { return false };
    let (mut x, mut y) = (vec![0; 1 << 18], vec![0; 1 << 18]);
    loop {
        let Ok(n) = a.read(&mut x) else { return false };
        if n == 0 {
            return b.read(&mut y).is_ok_and(|n| n == 0);
        }
        if stop.load(Ordering::Relaxed) || b.read_exact(&mut y[..n]).is_err() || x[..n] != y[..n] {
            return false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{Duration, UNIX_EPOCH};
    fn put(p: PathBuf, text: &[u8], t: u64) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, text).unwrap();
        File::open(&p).unwrap().set_modified(UNIX_EPOCH + Duration::from_secs(t)).unwrap();
    }
    fn run(a: &Path, b: &Path) -> Found {
        compare(a, b, false, &AtomicBool::new(false), &AtomicUsize::new(0)).unwrap()
    }
    #[test]
    fn what_a_merge_takes() {
        let t = tempfile::tempdir().unwrap();
        let (a, b) = (t.path().join("from/x"), t.path().join("to/x"));
        put(a.join("same"), b"1", 1000);
        put(b.join("same"), b"1", 1000);
        put(a.join("in/new"), b"1", 1000);
        put(a.join("in/other"), b"1", 1000);
        put(b.join("in/other"), b"22", 1000);
        put(a.join("lone/f"), b"1", 1000);
        put(a.join("kind"), b"1", 1000);
        put(b.join("kind/f"), b"1", 1000);
        // a vault is one thing, whatever is in it
        put(a.join("v/gocryptfs.conf"), b"1", 1000);
        put(b.join("v/gocryptfs.conf"), b"2", 1000);
        std::os::unix::fs::symlink("in", a.join("link")).unwrap();
        fs::create_dir(b.join("link")).unwrap();
        let mut m = merge(std::slice::from_ref(&a), &t.path().join("to"), |p, d| Some(d.join(p.file_name()?)), &AtomicBool::new(false));
        m.new.sort();
        m.clash.sort();
        assert_eq!(m.new, [(a.join("in/new"), b.join("in")), (a.join("lone"), b.clone())]);
        assert_eq!(m.same, [a.join("same")]);
        assert_eq!(m.clash, [(a.join("in/other"), b.join("in")), (a.join("kind"), b.clone()), (a.join("link"), b.clone()), (a.join("v"), b.clone())]);
        assert!(m.bad.is_empty());
        // never a folder with its own parent
        assert!(!mergeable(&a.join("in"), &a) && !mergeable(&a, &a.join("in")) && !mergeable(&a, &a));
    }
    #[test]
    fn counts_in_a_folder_that_is_missing_too() {
        let t = tempfile::tempdir().unwrap();
        let (a, b) = (t.path().join("a"), t.path().join("b"));
        fs::create_dir(&b).unwrap();
        (0..30).for_each(|i| put(a.join(format!("only/{i}")), b"1", 1000));
        let seen = AtomicUsize::new(0);
        let f = compare(&a, &b, false, &AtomicBool::new(false), &seen).unwrap();
        assert_eq!((f.rows.len(), f.rows[0].left.unwrap().size, seen.into_inner()), (1, 30, 31));
    }
    #[test]
    fn finds_every_kind_of_difference() {
        let t = tempfile::tempdir().unwrap();
        let (a, b) = (t.path().join("a"), t.path().join("b"));
        for d in [&a, &b] {
            put(d.join("same.txt"), b"1", 1000);
            fs::create_dir_all(d.join("empty")).unwrap();
        }
        put(a.join("copied.txt"), b"later", 1000);
        put(b.join("copied.txt"), b"later", 9000);
        put(a.join("fat.txt"), b"1", 1001);
        put(b.join("fat.txt"), b"2", 1003);
        put(a.join("עמוק/בפנים/x.txt"), b"new", 5000);
        put(b.join("עמוק/בפנים/x.txt"), b"old", 1000);
        put(a.join("y.txt"), b"old", 1000);
        put(b.join("y.txt"), b"longer", 5000);
        put(a.join("z.txt"), b"old", 1000);
        put(b.join("z.txt"), b"longer", 1001);
        put(a.join("dir/1"), b"12345", 1000);
        put(a.join("dir/2"), b"12345", 1000);
        put(b.join("lone"), b"", 1000);
        put(a.join("kind"), b"", 1000);
        put(b.join("kind/f"), b"", 1000);
        put(a.join(".hidden"), b"", 1000);
        for (d, to) in [(&a, "same.txt"), (&b, "same.txt")] {
            std::os::unix::fs::symlink(to, d.join("link")).unwrap();
        }
        // larger than nothing, but not here: a file of the cloud
        for (d, at) in [(&a, 1000), (&b, 5000)] {
            put(d.join("cloud"), b"", at);
            let f = fs::OpenOptions::new().write(true).open(d.join("cloud")).unwrap();
            f.set_len(100_000).unwrap();
            f.set_modified(UNIX_EPOCH + Duration::from_secs(at)).unwrap();
        }
        let f = run(&a, &b);
        let got: Vec<(&str, Is)> = f.rows.iter().map(|r| (r.rel.to_str().unwrap(), r.is)).collect();
        assert_eq!(got, [("dir", Is::OnlyLeft), ("lone", Is::OnlyRight), ("עמוק/בפנים/x.txt", Is::NewLeft), ("y.txt", Is::NewRight), ("fat.txt", Is::Differ), ("kind", Is::Differ), ("z.txt", Is::Differ), ("cloud", Is::Unread)]);
        assert_eq!(f.rows[0].left.unwrap().size, 10);
        assert!(f.rows[0].right.is_none());
        // same, copied and the link
        assert_eq!(f.same, 3);
        let back = run(&b, &a);
        assert_eq!(back.rows.iter().filter(|r| r.is == Is::NewRight).map(|r| r.rel.to_str().unwrap()).collect::<Vec<_>>(), ["עמוק/בפנים/x.txt"]);
        assert!(compare(&a, &t.path().join("none"), false, &AtomicBool::new(false), &AtomicUsize::new(0)).is_none());
        assert!(compare(&a, &b, false, &AtomicBool::new(true), &AtomicUsize::new(0)).is_none());
    }
    #[test]
    fn one_size_and_time_is_no_proof() {
        let t = tempfile::tempdir().unwrap();
        let (a, b) = (t.path().join("a/d"), t.path().join("b/d"));
        put(a.join("x"), b"one", 1000);
        put(b.join("x"), b"two", 1000);
        assert_eq!(run(&a, &b).rows[0].is, Is::Differ);
        // even to the last digit, when files will be moved because of it
        for d in [&a, &b] {
            File::open(d.join("x")).unwrap().set_modified(UNIX_EPOCH + Duration::new(1000, 7)).unwrap();
        }
        let m = merge(std::slice::from_ref(&a), &t.path().join("b"), |p, d| Some(d.join(p.file_name()?)), &AtomicBool::new(false));
        assert_eq!((m.same.len(), m.clash.len()), (0, 1));
    }
    #[test]
    fn contents_decide_when_dates_do_not() {
        let t = tempfile::tempdir().unwrap();
        let (mut x, n) = (vec![7u8; 600_000], AtomicBool::new(false));
        put(t.path().join("a"), &x, 1);
        put(t.path().join("b"), &x, 1);
        assert!(equal(&t.path().join("a"), &t.path().join("b"), &n));
        x[599_999] = 8;
        put(t.path().join("b"), &x, 1);
        assert!(!equal(&t.path().join("a"), &t.path().join("b"), &n));
    }
}
