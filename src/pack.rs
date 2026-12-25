//! Reading and writing archives with libarchive. This module only reads from
//! the disk; what comes out of an archive is handed on to `ops`, which decides
//! where it goes, and what is packed is written into a file `ops` has opened.

use crate::ops::{Fault, Job};
use std::collections::{HashMap, HashSet};
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Once};

type Res<T> = Result<T, Fault>;
type Ptr = *mut c_void;
#[link(name = "archive")]
extern "C" {
    fn archive_read_new() -> Ptr;
    fn archive_read_free(a: Ptr) -> c_int;
    fn archive_read_support_filter_all(a: Ptr) -> c_int;
    fn archive_read_support_format_all(a: Ptr) -> c_int;
    fn archive_read_support_format_raw(a: Ptr) -> c_int;
    fn archive_read_add_passphrase(a: Ptr, p: *const c_char) -> c_int;
    fn archive_read_open_filename(a: Ptr, f: *const c_char, block: usize) -> c_int;
    fn archive_read_next_header(a: Ptr, e: *mut Ptr) -> c_int;
    fn archive_read_data(a: Ptr, b: *mut c_void, n: usize) -> isize;
    fn archive_filter_bytes(a: Ptr, n: c_int) -> i64;
    fn archive_format(a: Ptr) -> c_int;
    fn archive_errno(a: Ptr) -> c_int;
    fn archive_error_string(a: Ptr) -> *const c_char;
    fn archive_entry_new() -> Ptr;
    fn archive_entry_free(e: Ptr);
    fn archive_entry_pathname(e: Ptr) -> *const c_char;
    fn archive_entry_pathname_utf8(e: Ptr) -> *const c_char;
    fn archive_entry_symlink(e: Ptr) -> *const c_char;
    fn archive_entry_hardlink(e: Ptr) -> *const c_char;
    fn archive_entry_size(e: Ptr) -> i64;
    fn archive_entry_mtime(e: Ptr) -> i64;
    fn archive_entry_filetype(e: Ptr) -> u32;
    fn archive_entry_perm(e: Ptr) -> u32;
    fn archive_entry_is_encrypted(e: Ptr) -> c_int;
    fn archive_entry_set_pathname_utf8(e: Ptr, p: *const c_char);
    fn archive_entry_set_symlink_utf8(e: Ptr, p: *const c_char);
    fn archive_entry_set_size(e: Ptr, n: i64);
    fn archive_entry_set_mtime(e: Ptr, t: i64, ns: libc::c_long);
    fn archive_entry_set_filetype(e: Ptr, t: u32);
    fn archive_entry_set_perm(e: Ptr, p: u32);
    fn archive_write_new() -> Ptr;
    fn archive_write_free(a: Ptr) -> c_int;
    fn archive_write_close(a: Ptr) -> c_int;
    fn archive_write_set_format_zip(a: Ptr) -> c_int;
    fn archive_write_set_format_7zip(a: Ptr) -> c_int;
    fn archive_write_set_format_pax_restricted(a: Ptr) -> c_int;
    fn archive_write_add_filter_gzip(a: Ptr) -> c_int;
    fn archive_write_add_filter_xz(a: Ptr) -> c_int;
    fn archive_write_add_filter_zstd(a: Ptr) -> c_int;
    fn archive_write_set_options(a: Ptr, o: *const c_char) -> c_int;
    fn archive_write_set_passphrase(a: Ptr, p: *const c_char) -> c_int;
    fn archive_write_open_fd(a: Ptr, fd: c_int) -> c_int;
    fn archive_write_header(a: Ptr, e: Ptr) -> c_int;
    fn archive_write_data(a: Ptr, b: *const c_void, n: usize) -> isize;
}
const EOF: c_int = 1;
const OK: c_int = 0;
const WARN: c_int = -20;
const FORMAT_ZIP: c_int = 0x50000;
const FORMAT_7Z: c_int = 0xe0000;
const FORMAT_MASK: c_int = 0xff0000;

/// libarchive converts names by the locale; without UTF-8 it could not.
fn ready() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // SAFETY: both return or take plain strings; called once, before any
        // archive is opened.
        unsafe {
            let c = CStr::from_ptr(libc::nl_langinfo(libc::CODESET));
            if c.to_bytes() != b"UTF-8" {
                libc::setlocale(libc::LC_CTYPE, c"C.UTF-8".as_ptr());
            }
        }
    });
}

const KNOWN: &[&str] = &["zip", "7z", "rar", "tar", "tgz", "txz", "tbz2", "tbz", "tzst", "gz", "xz", "bz2", "zst", "cab", "iso"];
/// Whether Klasor looks inside a file of this name.
pub fn is_archive(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(s, e)| !s.is_empty() && KNOWN.contains(&e.to_lowercase().as_str()))
}
/// "a.tar.gz" gives "a".
pub fn stem(name: &str) -> &str {
    let s = name.rsplit_once('.').map_or(name, |x| x.0);
    match s.rsplit_once('.') {
        Some((t, e)) if e.eq_ignore_ascii_case("tar") && !t.is_empty() => t,
        _ => s,
    }
}
/// One compressed file rather than an archive: "notes.txt.gz".
fn single(name: &str) -> bool {
    let n = name.to_lowercase();
    ["gz", "xz", "bz2", "zst"].iter().any(|e| n.ends_with(&format!(".{e}")) && !n.ends_with(&format!(".tar.{e}")))
}
/// The archive that a path leads into, and the way inside it.
pub fn split(p: &Path) -> Option<(PathBuf, PathBuf)> {
    // almost every path has no such name in it, and then nothing is looked up
    p.ancestors().filter(|a| a.file_name().is_some_and(|n| is_archive(&n.to_string_lossy()))).find(|a| a.is_file()).map(|a| (a.into(), p.strip_prefix(a).unwrap().into()))
}

#[derive(Clone, Debug, PartialEq)]
pub enum What {
    File,
    Dir,
    Link(PathBuf),
    /// The same contents as another file in the archive.
    Same(PathBuf),
    Other,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub path: PathBuf,
    pub what: What,
    pub size: u64,
    pub mtime: i64,
    pub run: bool,
    pub locked: bool,
}

/// Names in old ZIP files from a Hebrew Windows are in its DOS character set.
fn text(b: &[u8]) -> String {
    if let Ok(s) = std::str::from_utf8(b) {
        return s.into();
    }
    const HIGH: &str = "אבגדהוזחטיךכלםמןנסעףפץצקרשת¢£¥₧ƒáíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{a0}";
    let high: Vec<char> = HIGH.chars().collect();
    b.iter().map(|&c| if c < 128 { c as char } else { high[c as usize - 128] }).collect()
}
/// A name as a path that stays inside. None for one that tries to leave.
fn inside(name: &str) -> Option<PathBuf> {
    let name = if name.contains('/') { name.to_string() } else { name.replace('\\', "/") };
    let mut p = PathBuf::new();
    for c in Path::new(&name).components() {
        match c {
            Component::Normal(x) => p.push(x),
            Component::ParentDir => return None,
            _ => {}
        }
    }
    Some(p)
}

struct Reader(Ptr);
impl Drop for Reader {
    fn drop(&mut self) {
        // SAFETY: made by archive_read_new and freed once.
        unsafe { archive_read_free(self.0) };
    }
}
fn message(a: Ptr) -> String {
    // SAFETY: a valid archive; the string is copied at once.
    unsafe {
        let s = archive_error_string(a);
        if s.is_null() { String::new() } else { CStr::from_ptr(s).to_string_lossy().into_owned() }
    }
}
fn fault(a: Ptr) -> Fault {
    let m = message(a);
    let l = m.to_lowercase();
    if l.contains("passphrase") {
        return Fault::Password;
    }
    if l.contains("encrypt") {
        // SAFETY: a valid archive.
        let zip = unsafe { archive_format(a) } & FORMAT_MASK == FORMAT_ZIP;
        return if zip { Fault::Password } else { Fault::Locked };
    }
    // SAFETY: a valid archive.
    match unsafe { archive_errno(a) } {
        e @ (libc::ENOSPC | libc::EDQUOT | libc::EACCES | libc::ENOENT | libc::EIO | libc::EROFS) => io::Error::from_raw_os_error(e).into(),
        _ => Fault::Archive(m),
    }
}
impl Read for Reader {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        // SAFETY: the buffer is valid for its length.
        let n = unsafe { archive_read_data(self.0, b.as_mut_ptr().cast(), b.len()) };
        if n < 0 { Err(io::Error::other("archive")) } else { Ok(n as usize) }
    }
}

/// Goes through an archive. `f` gets every item and may read its contents.
/// Returns the names that were passed over because they lead outside.
/// `extract` says that contents will be read, not only names.
pub fn walk(file: &Path, extract: bool, pw: Option<&str>, job: &Job, f: &mut dyn FnMut(&Item, &mut dyn Read) -> Res<bool>) -> Res<Vec<String>> {
    ready();
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let c = CString::new(file.as_os_str().as_bytes()).map_err(|_| Fault::Archive(String::new()))?;
    let mut bad = vec![];
    // SAFETY: the archive is valid until `r` is dropped, entries are used only
    // until the next header, and all strings are copied before that.
    unsafe {
        let mut r = Reader(archive_read_new());
        let a = r.0;
        archive_read_support_filter_all(a);
        if single(&name) {
            archive_read_support_format_raw(a);
        } else {
            archive_read_support_format_all(a);
        }
        if let Some(p) = pw.and_then(|p| CString::new(p).ok()) {
            archive_read_add_passphrase(a, p.as_ptr());
        }
        if archive_read_open_filename(a, c.as_ptr(), 1 << 17) != OK {
            return Err(fault(a));
        }
        let mut seen = 0;
        loop {
            job.check()?;
            let mut e: Ptr = std::ptr::null_mut();
            match archive_read_next_header(a, &mut e) {
                EOF => return Ok(bad),
                OK | WARN => {}
                _ => return Err(fault(a)),
            }
            let get = |f: unsafe extern "C" fn(Ptr) -> *const c_char| {
                let s = f(e);
                (!s.is_null()).then(|| text(CStr::from_ptr(s).to_bytes()))
            };
            let raw = if single(&name) { stem(&name).to_string() } else { get(archive_entry_pathname).or_else(|| get(archive_entry_pathname_utf8)).unwrap_or_default() };
            let what = match (get(archive_entry_hardlink), archive_entry_filetype(e)) {
                (Some(h), _) => inside(&h).map_or(What::Other, What::Same),
                (_, libc::S_IFLNK) => What::Link(get(archive_entry_symlink).unwrap_or_default().into()),
                (_, libc::S_IFDIR) => What::Dir,
                (_, libc::S_IFREG | 0) => What::File,
                _ => What::Other,
            };
            let now = archive_filter_bytes(a, -1).max(seen);
            (job.bytes)((now - seen) as u64);
            seen = now;
            // no drive takes a longer one
            let Some(path) = inside(&raw).filter(|p| p.as_os_str().len() <= 4096) else {
                bad.push(raw.chars().take(200).collect());
                continue;
            };
            if path.as_os_str().is_empty() {
                continue;
            }
            let it = Item {
                path,
                what,
                size: archive_entry_size(e).max(0) as u64,
                mtime: archive_entry_mtime(e),
                run: archive_entry_perm(e) & 0o111 != 0,
                locked: archive_entry_is_encrypted(e) != 0,
            };
            let mut counted = Counted { r: &mut r, job, seen: &mut seen };
            let r = f(&it, &mut counted).and_then(|on| {
                // libarchive 3.7 loses its place in a 7z when a file is skipped
                // and a later one read; so nothing is skipped once files are read
                if it.what == What::File && on && extract && archive_format(a) & FORMAT_MASK == FORMAT_7Z {
                    io::copy(&mut counted, &mut io::sink())?;
                }
                Ok(on)
            });
            match r {
                Ok(true) => {}
                Ok(false) => return Ok(bad),
                // the archive knows better than the reader what went wrong
                Err(Fault::Io(x)) if x.kind() == io::ErrorKind::Other => return Err(fault(a)),
                Err(x) => return Err(x),
            }
        }
    }
}
struct Counted<'a> {
    r: &'a mut Reader,
    job: &'a Job<'a>,
    seen: &'a mut i64,
}
impl Read for Counted<'_> {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        if self.job.stop.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let n = self.r.read(b)?;
        // SAFETY: the archive is open for as long as this borrows it.
        let now = unsafe { archive_filter_bytes(self.r.0, -1) }.max(*self.seen);
        (self.job.bytes)((now - *self.seen) as u64);
        *self.seen = now;
        Ok(n)
    }
}

type Known = (PathBuf, i64, u64, Arc<Vec<Item>>);
/// The most that is listed from one archive: things in it, and bytes of names.
const MOST: usize = if cfg!(test) { 3000 } else { 1_000_000 };
const MOST_NAMES: usize = 256 << 20;
static LISTS: Mutex<Vec<Known>> = Mutex::new(vec![]);
fn known(file: &Path) -> Option<Arc<Vec<Item>>> {
    let m = file.metadata().ok()?;
    LISTS.lock().unwrap().iter().find(|k| k.0 == file && k.1 == m.mtime() && k.2 == m.len()).map(|k| k.3.clone())
}
/// Everything in an archive, with the folders that are only implied by the
/// names of files. Remembered, since each look means reading it through.
pub fn list(file: &Path, stop: &AtomicBool) -> Res<Arc<Vec<Item>>> {
    if let Some(l) = known(file) {
        return Ok(l);
    }
    let m = file.metadata()?;
    let (mut v, mut room): (Vec<Item>, usize) = (vec![], MOST_NAMES);
    walk(file, false, None, &Job { stop, bytes: &|_| {} }, &mut |i, _| {
        room = room.checked_sub(i.path.as_os_str().len()).ok_or(Fault::Huge)?;
        if v.len() >= MOST {
            return Err(Fault::Huge);
        }
        v.push(i.clone());
        Ok(true)
    })?;
    let mut have: HashSet<PathBuf> = v.iter().filter(|i| i.what == What::Dir).map(|i| i.path.clone()).collect();
    let mut more = vec![];
    for i in &v {
        for d in i.path.ancestors().skip(1).filter(|d| !d.as_os_str().is_empty()) {
            if !have.insert(d.into()) {
                break;
            }
            room = room.checked_sub(d.as_os_str().len()).ok_or(Fault::Huge)?;
            more.push(Item { path: d.into(), what: What::Dir, size: 0, mtime: i.mtime, run: false, locked: false });
        }
    }
    v.extend(more);
    let l = Arc::new(v);
    let mut all = LISTS.lock().unwrap();
    all.retain(|k| k.0 != file);
    all.push((file.into(), m.mtime(), m.len(), l.clone()));
    while all.len() > 6 || all.len() > 1 && all.iter().map(|k| k.3.len()).sum::<usize>() > MOST {
        all.remove(0);
    }
    Ok(l)
}
/// The items as a tree: which one, and how deep, folders before files. Of
/// several with one name only the last, as when they are unpacked.
pub fn tree(l: &[Item]) -> Vec<(usize, usize)> {
    let mut last: HashMap<&Path, usize> = HashMap::new();
    l.iter().enumerate().for_each(|(i, x)| { last.insert(&x.path, i); });
    let mut under: HashMap<&Path, Vec<usize>> = HashMap::new();
    for (p, i) in last {
        under.entry(p.parent().unwrap_or(Path::new(""))).or_default().push(i);
    }
    // the first one is taken from the end
    let name = |i: usize| gtk::glib::FilenameCollationKey::from(&*l[i].path.file_name().unwrap_or_default().to_string_lossy());
    under.values_mut().for_each(|v| v.sort_by_cached_key(|i| std::cmp::Reverse((l[*i].what != What::Dir, name(*i)))));
    let mut todo: Vec<(usize, usize)> = under.remove(Path::new("")).unwrap_or_default().into_iter().map(|i| (i, 0)).collect();
    let mut out = vec![];
    while let Some((i, deep)) = todo.pop() {
        out.push((i, deep));
        todo.extend(under.remove(l[i].path.as_path()).unwrap_or_default().into_iter().map(|i| (i, deep + 1)));
    }
    out
}
/// What is already known about a path inside an archive, without reading it.
pub fn recall(p: &Path) -> Option<Item> {
    let (file, inner) = split(p)?;
    known(&file)?.iter().rev().find(|i| i.path == inner).cloned()
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Zip,
    SevenZ,
    TarGz,
    TarXz,
    TarZst,
}
impl Kind {
    pub const ALL: [Kind; 5] = [Kind::Zip, Kind::SevenZ, Kind::TarGz, Kind::TarXz, Kind::TarZst];
    pub fn ext(self) -> &'static str {
        match self {
            Kind::Zip => "zip",
            Kind::SevenZ => "7z",
            Kind::TarGz => "tar.gz",
            Kind::TarXz => "tar.xz",
            Kind::TarZst => "tar.zst",
        }
    }
}
struct Writer(Ptr);
impl Drop for Writer {
    fn drop(&mut self) {
        // SAFETY: made by archive_write_new and freed once.
        unsafe { archive_write_free(self.0) };
    }
}
/// Packs files and folders into `out`, which is new and empty. Links are kept
/// as links.
pub fn create(files: &[PathBuf], out: &File, kind: Kind, pw: Option<&str>, job: &Job) -> Res<()> {
    ready();
    // SAFETY: the archive is valid until `w` is dropped, and `out` outlives it.
    unsafe {
        let w = Writer(archive_write_new());
        let a = w.0;
        let ok = |r: c_int| if r == OK || r == WARN { Ok(()) } else { Err(fault(a)) };
        let set = |o: &CStr| ok(archive_write_set_options(a, o.as_ptr()));
        match kind {
            Kind::Zip => {
                ok(archive_write_set_format_zip(a))?;
                set(c"hdrcharset=UTF-8")?;
                if let Some(p) = pw.filter(|p| !p.is_empty()) {
                    set(c"zip:encryption=aes256")?;
                    let p = CString::new(p).map_err(|_| Fault::Password)?;
                    ok(archive_write_set_passphrase(a, p.as_ptr()))?;
                }
            }
            Kind::SevenZ => ok(archive_write_set_format_7zip(a))?,
            _ => {
                match kind {
                    Kind::TarGz => ok(archive_write_add_filter_gzip(a))?,
                    Kind::TarXz => ok(archive_write_add_filter_xz(a))?,
                    _ => ok(archive_write_add_filter_zstd(a))?,
                }
                ok(archive_write_set_format_pax_restricted(a))?;
                set(c"hdrcharset=UTF-8")?;
                // uses all processors where the library was built for it
                let _ = set(if kind == Kind::TarXz { c"xz:threads=0" } else { c"zstd:threads=0" });
            }
        }
        ok(archive_write_open_fd(a, out.as_raw_fd()))?;
        for f in files {
            let name = f.file_name().ok_or(Fault::Protected)?;
            add(a, f, Path::new(name), out, job)?;
        }
        ok(archive_write_close(a))
    }
}
/// SAFETY: `a` is an open archive for writing.
unsafe fn add(a: Ptr, from: &Path, name: &Path, out: &File, job: &Job) -> Res<()> {
    job.check()?;
    let m = from.symlink_metadata()?;
    // the archive itself, when it is made inside a folder that is packed
    if out.metadata().is_ok_and(|o| (o.dev(), o.ino()) == (m.dev(), m.ino())) {
        return Ok(());
    }
    let t = m.file_type();
    if !(t.is_file() || t.is_dir() || t.is_symlink()) {
        // pipes and sockets have no contents to keep
        return Ok(());
    }
    // a name that is not text is read the way it is when unpacking, so that
    // two such names stay two
    let c = |p: &Path| CString::new(text(p.as_os_str().as_bytes())).map_err(|_| Fault::Special);
    struct Free(Ptr);
    impl Drop for Free {
        fn drop(&mut self) {
            // SAFETY: made by archive_entry_new and freed once.
            unsafe { archive_entry_free(self.0) };
        }
    }
    let entry = Free(archive_entry_new());
    let e = entry.0;
    archive_entry_set_pathname_utf8(e, c(name)?.as_ptr());
    archive_entry_set_mtime(e, m.mtime(), m.mtime_nsec());
    archive_entry_set_perm(e, m.mode() & 0o777);
    archive_entry_set_filetype(e, m.mode() & libc::S_IFMT);
    archive_entry_set_size(e, if t.is_file() { m.len() as i64 } else { 0 });
    if t.is_symlink() {
        archive_entry_set_symlink_utf8(e, c(&std::fs::read_link(from)?)?.as_ptr());
    }
    // opened first, so that a file without permission stops it here
    let src = if t.is_file() { Some(File::open(from)?) } else { None };
    if !matches!(archive_write_header(a, e), OK | WARN) {
        return Err(fault(a));
    }
    if let Some(mut s) = src {
        let (mut b, mut left) = (vec![0u8; 1 << 18], m.len());
        while left > 0 {
            job.check()?;
            let want = b.len().min(left as usize);
            let n = s.read(&mut b[..want])?;
            if n == 0 {
                return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
            }
            if archive_write_data(a, b.as_ptr().cast(), n) < 0 {
                return Err(fault(a));
            }
            left -= n as u64;
            (job.bytes)(n as u64);
        }
    }
    if t.is_dir() {
        let mut v: Vec<_> = std::fs::read_dir(from)?.collect::<Result<_, _>>()?;
        v.sort_by_key(|e| e.file_name());
        for x in v {
            add(a, &x.path(), &name.join(x.file_name()), out, job)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_tree_of_the_names() {
        let it = |p: &str, what: What| Item { path: p.into(), what, size: 1, mtime: 0, run: false, locked: false };
        let l = [it("b.txt", What::File), it("a/x/10.txt", What::File), it("a/x/2.txt", What::File), it("a", What::Dir), it("a/y.txt", What::File), it("a/x", What::Dir), it("b.txt", What::File), it("א", What::Dir)];
        let v: Vec<String> = tree(&l).into_iter().map(|(i, d)| format!("{d} {}", l[i].path.display())).collect();
        assert_eq!(v, ["0 a", "1 a/x", "2 a/x/2.txt", "2 a/x/10.txt", "1 a/y.txt", "0 א", "0 b.txt"]);
        assert_eq!(tree(&l).last().unwrap().0, 6);
        assert!(tree(&[]).is_empty());
    }
    #[test]
    fn names() {
        assert!(is_archive("a.ZIP") && is_archive("a.tar.gz") && !is_archive(".zip") && !is_archive("a.docx"));
        assert_eq!((stem("a.tar.gz"), stem("a.b.zip"), stem("notes.txt.gz")), ("a", "a.b", "notes.txt"));
        assert!(single("notes.txt.gz") && !single("a.tar.gz") && !single("a.tgz"));
        // שלום.txt as a Hebrew Windows wrote it
        assert_eq!(text(b"\x99\x8c\x85\x8d.txt"), "שלום.txt");
        assert_eq!(inside("/a//b/./c"), Some("a/b/c".into()));
        assert_eq!(inside("a\\b.txt"), Some("a/b.txt".into()));
        assert_eq!(inside("../x"), None);
        assert_eq!(inside("a/../../x"), None);
    }
}
