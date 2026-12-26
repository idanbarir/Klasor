//! What fills a folder: every file under it, weighed as it lies on the disk,
//! and how the weights are laid out as rectangles.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum What {
    Dir,
    File,
    /// The many small files of a folder, taken together.
    Rest,
}
#[derive(Debug)]
pub struct Node {
    pub name: Box<OsStr>,
    pub size: u64,
    pub files: u64,
    pub what: What,
    /// From the largest to the smallest.
    pub kids: Vec<Node>,
}
#[derive(Default)]
pub struct Progress {
    pub stop: AtomicBool,
    pub files: AtomicU64,
    pub bytes: AtomicU64,
    /// Folders that may not be read.
    pub locked: AtomicU64,
}
/// Files of one folder that are listed by name; beyond that only the sum is
/// kept, so that a whole drive fits in memory.
const NAMED: usize = 200;

struct Scan<'a> {
    p: &'a Progress,
    mounts: HashSet<PathBuf>,
    /// Files with several names are counted once.
    seen: HashSet<(u64, u64)>,
}
/// None if it was stopped.
pub fn scan(root: &Path, p: &Progress) -> Option<Node> {
    let table = std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    let mut s = Scan { p, mounts: mounts(&table), seen: HashSet::new() };
    s.dir(root, root.as_os_str().into())
}
/// Where other drives are attached.
fn mounts(table: &str) -> HashSet<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let plain = |s: &str| {
        // spaces and the like are written as \040
        let (b, mut v, mut i) = (s.as_bytes(), vec![], 0);
        while i < b.len() {
            match b.get(i + 1..i + 4).and_then(|o| u8::from_str_radix(std::str::from_utf8(o).ok()?, 8).ok()) {
                Some(c) if b[i] == b'\\' => {
                    v.push(c);
                    i += 4;
                }
                _ => {
                    v.push(b[i]);
                    i += 1;
                }
            }
        }
        PathBuf::from(OsString::from_vec(v))
    };
    table.lines().filter_map(|l| l.split(' ').nth(4)).map(plain).collect()
}
impl Scan<'_> {
    fn dir(&mut self, d: &Path, name: Box<OsStr>) -> Option<Node> {
        let mut n = Node { name, size: 0, files: 0, what: What::Dir, kids: vec![] };
        let Ok(list) = std::fs::read_dir(d) else {
            self.p.locked.fetch_add(1, Relaxed);
            return Some(n);
        };
        let mut files = vec![];
        for e in list.flatten() {
            if self.p.stop.load(Relaxed) {
                return None;
            }
            // links are not followed: what they point to is counted where it is
            let Ok(m) = e.metadata() else { continue };
            if m.is_dir() {
                let p = e.path();
                if !self.mounts.contains(&p) {
                    let k = self.dir(&p, e.file_name().into())?;
                    n.size += k.size;
                    n.files += k.files;
                    n.kids.push(k);
                }
                continue;
            }
            if m.nlink() > 1 && !self.seen.insert((m.dev(), m.ino())) {
                continue;
            }
            let size = m.blocks() * 512;
            self.p.files.fetch_add(1, Relaxed);
            self.p.bytes.fetch_add(size, Relaxed);
            n.size += size;
            n.files += 1;
            files.push(Node { name: e.file_name().into(), size, files: 1, what: What::File, kids: vec![] });
        }
        files.sort_by_key(|a| std::cmp::Reverse(a.size));
        if files.len() > NAMED + 1 {
            let r = files.split_off(NAMED);
            files.push(Node { name: OsString::new().into(), size: r.iter().map(|f| f.size).sum(), files: r.len() as u64, what: What::Rest, kids: vec![] });
        }
        n.kids.extend(files);
        n.kids.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.name.cmp(&b.name)));
        n.kids.shrink_to_fit();
        Some(n)
    }
}
impl Node {
    pub fn at(&self, way: &[usize]) -> Option<&Node> {
        way.iter().try_fold(self, |n, i| n.kids.get(*i))
    }
    /// The same place as names, which stay true when sizes change.
    pub fn names(&self, way: &[usize]) -> Vec<OsString> {
        let mut n = self;
        way.iter()
            .map_while(|i| {
                n = n.kids.get(*i)?;
                Some(n.name.to_os_string())
            })
            .collect()
    }
    /// As much of the way as still exists.
    pub fn way(&self, names: &[OsString]) -> Vec<usize> {
        let mut n = self;
        names
            .iter()
            .map_while(|x| {
                let i = n.kids.iter().position(|k| k.what != What::Rest && *k.name == **x)?;
                n = &n.kids[i];
                Some(i)
            })
            .collect()
    }
    pub fn remove(&mut self, names: &[OsString]) -> Option<Node> {
        let (first, rest) = names.split_first()?;
        let i = self.kids.iter().position(|k| k.what != What::Rest && *k.name == **first)?;
        let gone = if rest.is_empty() { self.kids.remove(i) } else { self.kids[i].remove(rest)? };
        self.size -= gone.size;
        self.files -= gone.files;
        self.sort();
        Some(gone)
    }
    /// Gives the node back when its folder is no longer there.
    pub fn insert(&mut self, dir: &[OsString], n: Node) -> Result<(), Node> {
        let (size, files) = (n.size, n.files);
        match dir.split_first() {
            None => self.kids.push(n),
            Some((d, rest)) => match self.kids.iter_mut().find(|k| k.what == What::Dir && *k.name == **d) {
                Some(k) => k.insert(rest, n)?,
                None => return Err(n),
            },
        }
        self.size += size;
        self.files += files;
        self.sort();
        Ok(())
    }
    fn sort(&mut self) {
        self.kids.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.name.cmp(&b.name)));
    }
}

/// x, y, width, height.
pub type Rect = [f64; 4];
/// Divides a rectangle by weight into parts that are as square as possible.
/// The weights go from the largest down (Bruls, Huizing and van Wijk).
pub fn squares(v: &[f64], [mut x, mut y, mut w, mut h]: Rect) -> Vec<Rect> {
    let mut out = Vec::with_capacity(v.len());
    let mut left: f64 = v.iter().sum();
    let mut i = 0;
    while i < v.len() && left > 0. && v[i] > 0. && w > 0. && h > 0. {
        let short = w.min(h);
        let area = w * h / left;
        let worst = |sum: f64, min: f64, max: f64| {
            let (s, side) = (sum * area, short * short);
            (side * max * area / (s * s)).max(s * s / (side * min * area))
        };
        // one more in the row for as long as that makes it better
        let (mut n, mut sum) = (1, v[i]);
        while let Some(next) = v.get(i + n).filter(|x| **x > 0.) {
            if worst(sum + next, *next, v[i]) > worst(sum, v[i + n - 1], v[i]) {
                break;
            }
            sum += next;
            n += 1;
        }
        let thick = sum * area / short;
        let mut at = 0.;
        for k in &v[i..i + n] {
            let long = k * area / thick;
            out.push(if w >= h { [x, y + at, thick, long] } else { [x + at, y, long, thick] });
            at += long;
        }
        if w >= h {
            x += thick;
            w -= thick;
        } else {
            y += thick;
            h -= thick;
        }
        left -= sum;
        i += n;
    }
    out.resize(v.len(), [0.; 4]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn weighs_and_changes() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        fs::create_dir_all(r.join("a/b")).unwrap();
        fs::write(r.join("a/b/big"), vec![1; 300_000]).unwrap();
        fs::write(r.join("small"), vec![1; 5000]).unwrap();
        fs::hard_link(r.join("a/b/big"), r.join("same")).unwrap();
        std::os::unix::fs::symlink(r.join("a"), r.join("link")).unwrap();
        for i in 0..NAMED + 50 {
            fs::write(r.join(format!("a/{i}")), "x").unwrap();
        }
        let p = Progress::default();
        let mut n = scan(r, &p).unwrap();
        // the file with two names counts once, the link does not lead anywhere
        assert_eq!(n.files, 3 + NAMED as u64 + 50);
        assert!(n.size >= 305_000 && n.size < 2_000_000, "{}", n.size);
        assert_eq!(n.size, n.kids.iter().map(|k| k.size).sum::<u64>());
        let a = n.kids.iter().find(|k| &*k.name == "a").unwrap();
        assert_eq!(a.kids.iter().find(|k| k.what == What::Rest).unwrap().files, 50);
        let (size, files) = (n.size, n.files);
        let s = |v: &[&str]| v.iter().map(OsString::from).collect::<Vec<_>>();
        let way = n.way(&s(&["a", "b"]));
        assert_eq!((way.len(), n.names(&way)), (2, s(&["a", "b"])));
        assert_eq!(n.way(&s(&["a", "gone", "b"])).len(), 1);
        let gone = n.remove(&s(&["a", "b"])).unwrap();
        assert_eq!(n.size + gone.size, size);
        assert!(n.remove(&s(&["a", "b"])).is_none());
        let gone = n.insert(&s(&["zz"]), gone).unwrap_err();
        assert_eq!(n.files + gone.files, files);
        n.insert(&s(&["a"]), gone).unwrap();
        assert_eq!((n.size, n.files), (size, files));
        p.stop.store(true, Relaxed);
        assert!(scan(r, &p).is_none());
    }
    #[test]
    fn mount_points() {
        let m = mounts("36 35 98:0 / /media/My\\040Disk rw - ext4 /dev/sdb1 rw\n25 1 0:1 / /proc rw - proc proc rw\n");
        assert!(m.contains(Path::new("/media/My Disk")) && m.contains(Path::new("/proc")));
    }
    #[test]
    fn rectangles_fill_the_space() {
        for (v, r) in [(vec![6., 6., 4., 3., 2., 2., 1.], [0., 0., 6., 4.]), (vec![1e12, 5., 1., 0., 0.], [3., 4., 500., 900.]), (vec![7.; 40], [0., 0., 300., 40.]), (vec![0.; 3], [0., 0., 9., 9.])] {
            let s = squares(&v, r);
            assert_eq!(s.len(), v.len());
            let (all, sum): (f64, f64) = (v.iter().sum(), r[2] * r[3]);
            for (a, q) in v.iter().zip(&s) {
                assert!((q[2] * q[3] - if all > 0. { a / all * sum } else { 0. }).abs() < 0.01 * sum.max(1.));
                assert!(q[2] == 0. || q[0] >= r[0] - 0.01 && q[0] + q[2] <= r[0] + r[2] + 0.01 && q[1] + q[3] <= r[1] + r[3] + 0.01, "{q:?}");
            }
        }
        // the example in the paper begins with two in a column
        assert_eq!(squares(&[6., 6., 4., 3., 2., 2., 1.], [0., 0., 6., 4.])[0], [0., 0., 3., 2.]);
    }
}
