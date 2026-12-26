//! Changing files: copy, move, rename, trash, delete, and undoing it.
//!
//! The rules this module keeps:
//! * System folders and the home folder itself are never changed (`risk`).
//! * Nothing is ever overwritten. Every file arrives under a free name with a
//!   rename that fails if the name is taken. "Replace" puts the old file in the
//!   trash, once the new one lies complete beside it.
//! * A file is copied under a temporary name and renamed when complete, so an
//!   interrupted copy never looks like a finished one.
//! * Moving to another drive removes the original only after the whole copy is
//!   written to the disk, read back and compared.
//! * What a drive does not take in a name is replaced, and the user is told.
//! * Every change is recorded as a `Step`, and undoing never destroys data:
//!   what undo takes away goes to the trash.

use crate::{pack, vault};
use gtk::glib;
use std::ffi::{CString, OsStr, OsString};
use std::fs::{self, File, Metadata};
use std::io::{self, ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Risk {
    Normal,
    /// Settings, keys, the standard folders: ask twice.
    Careful,
    /// The system and the home folder itself: refuse.
    Never,
}
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Moved { from: PathBuf, to: PathBuf },
    Made { path: PathBuf },
    /// `file` is where it lies in the trash.
    Trashed { from: PathBuf, file: PathBuf },
    /// Who may do what with it.
    Mode { path: PathBuf, was: u32, now: u32 },
    /// The names of its tags.
    Tags { path: PathBuf, was: Vec<String>, now: Vec<String> },
}
/// What is to change in who may do what. None stays as it is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Grant {
    /// For the owner, the group and all others: 0 nothing, 1 read, 2 also change.
    pub who: [Option<u8>; 3],
    /// May it run as a program? Only for files.
    pub run: Option<bool>,
}
impl Grant {
    /// The new mode of a file or folder that has `mode` now.
    pub fn on(&self, mode: u32, is_dir: bool) -> u32 {
        let mut m = mode;
        for (g, shift) in self.who.iter().zip([6, 3, 0]) {
            let Some(g) = g else { continue };
            let read = if *g > 0 { 4 } else { 0 };
            let write = if *g > 1 { 2 } else { 0 };
            // a folder that can be read can be entered
            let run = if *g == 0 { 0 } else if is_dir { 1 } else { m >> shift & 1 };
            m = m & !(7 << shift) | (read | write | run) << shift;
        }
        match self.run.filter(|_| !is_dir) {
            // whoever may read it
            Some(true) => m | m >> 2 & 0o111,
            Some(false) => m & !0o111,
            None => m,
        }
    }
}
#[derive(Debug)]
pub enum Fault {
    Io(io::Error),
    Stopped,
    /// The drive has no trash that can be used.
    NoTrash,
    /// A folder into itself.
    Inside,
    /// Not a file, folder or link.
    Special,
    Protected,
    NoSpace,
    /// A password is needed, or the one given is wrong.
    Password,
    /// Locked in a way that cannot be opened here.
    Locked,
    /// Damaged, or of an unknown kind.
    Archive(String),
    /// More names than there is memory for.
    Huge,
    /// A name that leads out of its archive.
    Outside,
    /// The drive does not keep who may do what.
    NoModes,
    /// The vault this is in was locked.
    Closed,
    /// An archive that does not hold what was put in it.
    Unlike,
    /// Someone wrote to it while it was being copied or moved.
    Changed,
    /// What a command of the user's own said when it failed.
    Command(String),
    /// Something failed, and these files could not get their old name back.
    /// This is where they are now.
    Astray(Box<Fault>, Vec<PathBuf>),
}
impl From<io::Error> for Fault {
    fn from(e: io::Error) -> Self {
        match e.raw_os_error() {
            Some(libc::ENOSPC | libc::EDQUOT) => Fault::NoSpace,
            _ => Fault::Io(e),
        }
    }
}
type Res<T> = Result<T, Fault>;

/// How a running job is watched and stopped.
pub struct Job<'a> {
    pub stop: &'a AtomicBool,
    pub bytes: &'a dyn Fn(u64),
}
impl Job<'_> {
    pub fn check(&self) -> Res<()> {
        if self.stop.load(Ordering::Relaxed) { Err(Fault::Stopped) } else { Ok(()) }
    }
}

/// The places the rules depend on. Passed in, so that tests never come near
/// the real ones.
#[derive(Clone, Debug)]
pub struct Ops {
    home: PathBuf,
    trash: PathBuf,
    /// Documents, Pictures and the like.
    standard: Vec<PathBuf>,
    system: &'static [&'static str],
    /// Read a moved file back and compare it before the original goes.
    pub check: bool,
    /// The folder that was last asked about, and whether it is on a drive
    /// that takes only the names that Windows takes.
    strict: Arc<Mutex<Option<(PathBuf, bool)>>>,
    /// Names that had to change for their new drive: before, and now.
    pub fitted: Arc<Mutex<Vec<(String, String)>>>,
}

pub fn exists(p: &Path) -> bool {
    p.symlink_metadata().is_ok()
}
fn cstr(p: &Path) -> io::Result<CString> {
    CString::new(p.as_os_str().as_bytes()).map_err(|_| io::Error::from(ErrorKind::InvalidInput))
}
/// A rename that refuses to replace anything.
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    let (a, b) = (cstr(from)?, cstr(to)?);
    // SAFETY: both are valid NUL-terminated strings that outlive the call.
    let r = unsafe { libc::syscall(libc::SYS_renameat2, libc::AT_FDCWD, a.as_ptr(), libc::AT_FDCWD, b.as_ptr(), libc::RENAME_NOREPLACE) };
    if r == 0 {
        return Ok(());
    }
    let e = io::Error::last_os_error();
    // some network and FUSE drives do not know the flag
    if matches!(e.raw_os_error(), Some(libc::EINVAL | libc::ENOSYS | libc::EOPNOTSUPP)) {
        return rename_claimed(from, to);
    }
    Err(e)
}
/// The same without help from the drive. The name is claimed first, with
/// something empty that no one else can have made, and that is what the rename
/// replaces. A folder can only take the place of an empty one.
fn rename_claimed(from: &Path, to: &Path) -> io::Result<()> {
    let dir = from.symlink_metadata()?.is_dir();
    if dir { fs::create_dir(to)? } else { File::create_new(to).map(drop)? }
    let mine = || to.symlink_metadata().is_ok_and(|m| if dir { m.is_dir() } else { m.is_file() && m.len() == 0 });
    if mine() && fs::rename(from, to).is_ok() {
        return Ok(());
    }
    // a server that replaces nothing at all: give the name back, and ask it
    // for the rename alone, which it will refuse if someone took the name
    let gone = if dir { fs::remove_dir(to) } else if mine() { fs::remove_file(to) } else { Err(ErrorKind::AlreadyExists.into()) };
    if gone.is_err() || exists(to) {
        return Err(ErrorKind::AlreadyExists.into());
    }
    fs::rename(from, to)
}
/// "name (2).ext": the first form of `name` that is free in `dir`.
pub fn free_name(dir: &Path, name: &OsStr, is_dir: bool) -> PathBuf {
    let first = dir.join(name);
    if !exists(&first) {
        return first;
    }
    if name.to_str().is_none() {
        return free_raw(dir, name.as_bytes(), is_dir);
    }
    let text = name.to_string_lossy();
    let (stem, ext) = match name.to_str().filter(|_| !is_dir).map(crate::format::split_ext) {
        Some((s, e)) if !e.is_empty() => (s, format!(".{e}")),
        _ => (&*text, String::new()),
    };
    // "a (2)" becomes "a (3)", not "a (2) (2)"
    let (stem, from) = match stem.strip_suffix(')').and_then(|s| s.rsplit_once(" (")).and_then(|(s, n)| Some((s, n.parse::<u32>().ok()?))) {
        Some((s, n)) if !s.is_empty() && n < 999 => (s, n + 1),
        _ => (stem, 2),
    };
    let mut stem = stem.to_string();
    (from..)
        .map(|n| {
            let tail = format!(" ({n}){ext}");
            while stem.len() + tail.len() > 255 && stem.pop().is_some() {}
            dir.join(format!("{stem}{tail}"))
        })
        .find(|p| !exists(p))
        .unwrap()
}
/// The same for a name that is not text, whose bytes stay as they are.
fn free_raw(dir: &Path, name: &[u8], is_dir: bool) -> PathBuf {
    let dot = name.iter().rposition(|c| *c == b'.').filter(|i| *i > 0 && !is_dir).unwrap_or(name.len());
    let (stem, ext) = name.split_at(dot);
    (2..).map(|n: u32| {
        let tail = [format!(" ({n})").as_bytes(), ext].concat();
        dir.join(OsStr::from_bytes(&[&stem[..stem.len().min(255usize.saturating_sub(tail.len()))], &tail].concat()))
    }).find(|p| !exists(p)).unwrap()
}
/// Runs `put` with free names until one works, in case another program takes
/// the name in between.
fn placed(dir: &Path, name: &OsStr, is_dir: bool, put: impl Fn(&Path) -> io::Result<()>) -> io::Result<PathBuf> {
    for _ in 0..50 {
        let to = free_name(dir, name, is_dir);
        match put(&to) {
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            r => return r.map(|_| to),
        }
    }
    Err(ErrorKind::AlreadyExists.into())
}
/// Would a Windows drive refuse this name, or keep it otherwise?
pub fn odd(n: &str) -> bool {
    n.ends_with(['.', ' ']) || n.contains(|c: char| c < ' ' || matches!(c, '"' | '*' | ':' | '<' | '>' | '?' | '\\' | '|'))
}
/// The nearest name that such a drive takes.
pub fn tame(n: &str) -> String {
    let mut o = String::new();
    for c in n.chars() {
        match c {
            // ת"ז gets the sign that Hebrew has for this
            '"' if o.ends_with(|c| matches!(c, 'א'..='ת')) => o.push('\u{5f4}'),
            '"' => o.push('\u{201d}'),
            ':' | '|' | '\\' => o.push('-'),
            '<' => o.push('('),
            '>' => o.push(')'),
            '?' => {}
            c if c < ' ' || c == '*' => o.push('_'),
            c => o.push(c),
        }
    }
    o.truncate(o.trim_end_matches(['.', ' ']).len());
    if o.is_empty() { "_".into() } else { o }
}
/// The kind of file system that `p` is on, as the system calls it.
fn drive_kind(p: &Path) -> Option<String> {
    let (p, all) = (p.canonicalize().ok()?, fs::read("/proc/self/mountinfo").ok()?);
    all.split(|c| *c == b'\n').filter_map(|l| {
        let f: Vec<&[u8]> = l.split(|c| *c == b' ').collect();
        let k = f.iter().position(|x| *x == b"-")?;
        let at = PathBuf::from(OsString::from_vec(vault::octal(f.get(4)?)));
        p.starts_with(&at).then(|| (at.components().count(), String::from_utf8_lossy(f.get(k + 1).unwrap_or(&&b""[..])).into_owned()))
        // of two at one place, the later one covers the other
    }).max_by_key(|x| x.0).map(|x| x.1)
}
/// Does the drive of this folder refuse names that Windows refuses?
pub fn is_strict(dir: &Path) -> bool {
    let k = drive_kind(dir).unwrap_or_default();
    if matches!(k.as_str(), "vfat" | "msdos" | "exfat" | "ntfs" | "ntfs3" | "fuseblk") {
        return true;
    }
    if !k.starts_with("fuse") && !matches!(k.as_str(), "cifs" | "smb3" | "9p") {
        return false;
    }
    // these may be anything: try, with a folder that is gone at once
    let probe = |tail: &str| {
        let mut p = temp_name(dir).into_os_string();
        p.push(tail);
        let ok = fs::create_dir(&p).is_ok();
        ok && fs::remove_dir(&p).is_ok()
    };
    !probe("\"") && probe("")
}
pub fn valid_name(n: &str) -> bool {
    !n.is_empty() && n != "." && n != ".." && n.len() <= 255 && !n.contains(['/', '\0'])
}
fn file_name(p: &Path) -> Res<&OsStr> {
    p.file_name().ok_or(Fault::Protected)
}
/// The path without links on the way, but keeping `p` itself if it is one.
fn real(p: &Path) -> PathBuf {
    match (p.parent().and_then(|d| d.canonicalize().ok()), p.file_name()) {
        (Some(d), Some(n)) => d.join(n),
        _ => p.to_path_buf(),
    }
}
/// Bytes in a file or a whole folder, for the progress bar.
pub fn weigh(p: &Path, stop: &AtomicBool) -> u64 {
    let (mut todo, mut n) = (vec![p.to_path_buf()], 0);
    while let Some(p) = todo.pop() {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let Ok(m) = p.symlink_metadata() else { continue };
        if m.is_dir() {
            todo.extend(fs::read_dir(&p).into_iter().flatten().flatten().map(|e| e.path()));
        } else if m.is_file() {
            n += m.len();
        }
    }
    n
}
fn census(p: &Path) -> usize {
    let inside = p.symlink_metadata().is_ok_and(|m| m.is_dir());
    1 + if inside { fs::read_dir(p).into_iter().flatten().flatten().map(|e| census(&e.path())).sum() } else { 0 }
}
/// Do two files, or two folders with all that is in them, hold the same?
/// Files are read from the drive itself where the system allows it, not from
/// what it still remembers of writing them. `names` are the renames that came
/// with the copy.
fn alike(a: &Path, b: &Path, names: &[Step], job: &Job) -> Res<bool> {
    job.check()?;
    let (m, n) = (a.symlink_metadata()?, b.symlink_metadata()?);
    if m.file_type() != n.file_type() {
        return Ok(false);
    }
    if m.is_symlink() {
        return Ok(fs::read_link(a)? == fs::read_link(b)?);
    }
    if m.is_dir() {
        for e in fs::read_dir(a)? {
            let e = e?;
            let p = e.path();
            let name = names.iter().find_map(|s| match s { Step::Moved { from, to } if *from == p => to.file_name(), _ => None }).map_or(e.file_name(), Into::into);
            if !alike(&p, &b.join(name), names, job)? {
                return Ok(false);
            }
        }
        return Ok(true);
    }
    let (mut a, mut b) = (File::open(a)?, File::open(b)?);
    // SAFETY: a hint about an open file; a refusal changes nothing.
    unsafe { libc::posix_fadvise(b.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
    let (mut x, mut y) = (vec![0; 1 << 20], vec![0; 1 << 20]);
    loop {
        job.check()?;
        let n = a.read(&mut x)?;
        if n == 0 {
            return Ok(b.read(&mut y)? == 0);
        }
        match b.read_exact(&mut y[..n]) {
            Err(e) if e.kind() == ErrorKind::UnexpectedEof => return Ok(false),
            r => r?,
        }
        if x[..n] != y[..n] {
            return Ok(false);
        }
        (job.bytes)(n as u64);
    }
}
fn same_stream(mut a: impl Read, b: &mut dyn Read) -> Res<bool> {
    let (mut x, mut y) = (vec![0; 1 << 18], vec![0; 1 << 18]);
    loop {
        let n = a.read(&mut x)?;
        if n == 0 {
            return Ok(b.read(&mut y)? == 0);
        }
        match b.read_exact(&mut y[..n]) {
            Err(e) if e.kind() == ErrorKind::UnexpectedEof => return Ok(false),
            r => r?,
        }
        if x[..n] != y[..n] {
            return Ok(false);
        }
    }
}
/// Was anything written in here after `since`? Copies keep the times of their
/// originals, so this tells what was edited or added later.
pub fn touched(p: &Path, since: std::time::SystemTime) -> bool {
    let mut todo = vec![p.to_path_buf()];
    let mut n = 0;
    while let Some(p) = todo.pop() {
        let Ok(m) = p.symlink_metadata() else { continue };
        n += 1;
        if m.modified().is_ok_and(|t| t > since) {
            return true;
        }
        if n > 1_000_000 {
            // not looked through, so nothing is promised
            return true;
        }
        if m.is_dir() {
            todo.extend(fs::read_dir(&p).into_iter().flatten().flatten().map(|e| e.path()));
        }
    }
    false
}
pub fn free_space(p: &Path) -> Option<u64> {
    let c = cstr(p).ok()?;
    let mut s = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: statvfs fills the struct when it returns 0.
    let s = unsafe { (libc::statvfs(c.as_ptr(), s.as_mut_ptr()) == 0).then(|| s.assume_init()) }?;
    Some(s.f_bavail as u64 * s.f_frsize as u64)
}
fn device(p: &Path) -> Option<u64> {
    p.metadata().ok().map(|m| m.dev())
}
/// Would moving into `dir` stay on the same drive?
pub fn same_drive(p: &Path, dir: &Path) -> bool {
    p.parent().and_then(device).is_some_and(|d| Some(d) == device(dir))
}
fn temp_name(dir: &Path) -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    dir.join(format!(".klasor-part-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)))
}
/// The name of an original that steps aside for a moment. It says what it was,
/// in case nobody is left to bring it back.
fn aside_name(dir: &Path, name: &OsStr) -> PathBuf {
    let t = temp_name(dir);
    let mut n = OsString::from(t.file_name().unwrap_or_default().to_string_lossy().replacen("part", "old", 1));
    if n.len() + 1 + name.len() <= 255 {
        n.push(".");
        n.push(name);
    }
    t.with_file_name(n)
}
/// Is this a name that Klasor gives for as long as it works?
pub fn passing(n: &OsStr) -> bool {
    n.as_bytes().starts_with(b".klasor-part-") || n.as_bytes().starts_with(b".klasor-old-")
}
/// What a Klasor that ended in the middle left behind: originals that stepped
/// aside, with their names, and copies that were never finished.
#[derive(Debug, PartialEq)]
pub struct Left {
    pub path: PathBuf,
    pub was: Option<OsString>,
}
pub fn left_behind(p: &Path) -> Option<Left> {
    let n = p.file_name()?;
    if !passing(n) {
        return None;
    }
    let b = n.as_bytes();
    let old = b.strip_prefix(b".klasor-old-");
    let rest = old.or(b.strip_prefix(b".klasor-part-"))?;
    let mut it = rest.splitn(2, |c| *c == b'-');
    let pid: u32 = std::str::from_utf8(it.next()?).ok()?.parse().ok()?;
    // still at work, here or in another process
    if pid == std::process::id() || fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|c| c.starts_with("klasor")) {
        return None;
    }
    // on a shared drive it can be another computer's work
    let m = p.symlink_metadata().ok()?;
    let far = !matches!(drive_kind(p.parent()?).as_deref(), Some("ext4" | "btrfs" | "xfs" | "tmpfs" | "f2fs" | "zfs" | "overlay"));
    if far && m.modified().ok().and_then(|t| t.elapsed().ok()).is_none_or(|t| t.as_secs() < 3600) {
        return None;
    }
    let was = old.map(|_| it.next().and_then(|x| x.splitn(2, |c| *c == b'.').nth(1)).map_or("Klasor".into(), |x| OsStr::from_bytes(x).to_os_string()));
    Some(Left { path: p.into(), was })
}
/// A folder's list of names, down to the drive. Not every drive can.
fn sync_dir(p: &Path) {
    let _ = File::open(p).and_then(|d| d.sync_all());
}
/// How each file looked, to know it again.
type Looks = std::collections::HashMap<PathBuf, (u64, i64, i64, Option<(i64, i64)>)>;
fn looks_of(p: &Path, m: &Metadata) -> (u64, i64, i64, Option<(i64, i64)>) {
    // removing one of two links changes this time of the other, and servers
    // make it up
    let c = (m.nlink() == 1 && !crate::system::is_far(p)).then(|| (m.ctime(), m.ctime_nsec()));
    (m.len(), m.mtime(), m.mtime_nsec(), c)
}
fn looks(p: &Path) -> io::Result<Looks> {
    let (mut todo, mut o) = (vec![p.to_path_buf()], Looks::default());
    while let Some(p) = todo.pop() {
        let m = p.symlink_metadata()?;
        if m.is_dir() {
            for e in fs::read_dir(&p)? {
                todo.push(e?.path());
            }
        } else {
            o.insert(p.clone(), looks_of(&p, &m));
        }
    }
    Ok(o)
}
/// Removes what still looks as it did. Tells if anything had to stay.
fn remove_known(p: &Path, was: &Looks) -> io::Result<bool> {
    let m = match p.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        m => m?,
    };
    if !m.is_dir() {
        if was.get(p) != Some(&looks_of(p, &m)) {
            return Ok(true);
        }
        return fs::remove_file(p).map(|_| false);
    }
    let mut stays = false;
    for e in fs::read_dir(p)? {
        stays |= remove_known(&e?.path(), was)?;
    }
    if stays {
        return Ok(true);
    }
    match fs::remove_dir(p) {
        Err(e) if e.kind() == ErrorKind::DirectoryNotEmpty => Ok(true),
        r => r.map(|_| false),
    }
}
fn set_times(p: &Path, m: &Metadata) {
    let t = |s: i64, n: i64| libc::timespec { tv_sec: s, tv_nsec: n };
    if let Ok(c) = cstr(p) {
        let ts = [t(m.atime(), m.atime_nsec()), t(m.mtime(), m.mtime_nsec())];
        // SAFETY: valid string and a two-element array, as utimensat requires.
        unsafe { libc::utimensat(libc::AT_FDCWD, c.as_ptr(), ts.as_ptr(), libc::AT_SYMLINK_NOFOLLOW) };
    }
}
fn set_mtime(p: &Path, t: i64) {
    if let Ok(c) = cstr(p) {
        let t = libc::timespec { tv_sec: t, tv_nsec: 0 };
        // SAFETY: valid string and a two-element array, as utimensat requires.
        unsafe { libc::utimensat(libc::AT_FDCWD, c.as_ptr(), [t, t].as_ptr(), libc::AT_SYMLINK_NOFOLLOW) };
    }
}
/// Gives a private folder the permissions any new folder has here.
fn open_up(p: &Path) {
    let probe = temp_name(p);
    if fs::create_dir(&probe).is_ok() {
        if let Ok(m) = probe.metadata() {
            let _ = fs::set_permissions(p, fs::Permissions::from_mode(m.mode() & 0o777));
        }
        let _ = fs::remove_dir(&probe);
    }
}
/// Notes that programs left on a file, tags among them. Drives that have no
/// room for them lose nothing that anyone would call the file.
fn copy_attrs(from: &Path, to: &Path) {
    let (Ok(a), Ok(b)) = (cstr(from), cstr(to)) else { return };
    let (mut names, mut v) = (vec![0u8; 64 << 10], vec![0u8; 64 << 10]);
    // SAFETY: valid strings, and buffers of the size that is told.
    let n = unsafe { libc::listxattr(a.as_ptr(), names.as_mut_ptr().cast(), names.len()) };
    names.truncate(n.max(0) as usize);
    for k in names.split(|c| *c == 0).filter(|k| k.starts_with(b"user.")) {
        let Ok(k) = CString::new(k) else { continue };
        // SAFETY: as above; what is written is what was read.
        unsafe {
            let n = libc::getxattr(a.as_ptr(), k.as_ptr(), v.as_mut_ptr().cast(), v.len());
            if n >= 0 {
                libc::setxattr(b.as_ptr(), k.as_ptr(), v.as_ptr().cast(), n as usize, 0);
            }
        }
    }
}
/// Who else may do what, beyond owner and group, where someone set that. After
/// the plain permissions, which would change it.
fn copy_acl(from: &Path, to: &Path) {
    let (Ok(a), Ok(b)) = (cstr(from), cstr(to)) else { return };
    let mut v = vec![0u8; 4096];
    for k in [c"system.posix_acl_access", c"system.posix_acl_default"] {
        // SAFETY: valid strings, a buffer of the size that is told, and what is
        // written is what was read.
        unsafe {
            let n = libc::getxattr(a.as_ptr(), k.as_ptr(), v.as_mut_ptr().cast(), v.len());
            if n > 0 {
                libc::setxattr(b.as_ptr(), k.as_ptr(), v.as_ptr().cast(), n as usize, 0);
            }
        }
    }
}
/// What the drive does not take in a name is replaced; `names` gets a step for
/// each, as if it had been renamed where it came from.
fn copy_inner(from: &Path, to: &Path, job: &Job, sync: bool, fit: &dyn Fn(&OsStr) -> Option<OsString>, names: &mut Vec<Step>) -> Res<()> {
    job.check()?;
    let mut m = from.symlink_metadata()?;
    let t = m.file_type();
    if t.is_symlink() {
        std::os::unix::fs::symlink(fs::read_link(from)?, to)?;
    } else if t.is_dir() {
        // private and writable while it is being filled
        fs::DirBuilder::new().mode(0o700).create(to)?;
        for e in fs::read_dir(from)? {
            let e = e?;
            let Some(n) = fit(&e.file_name()) else {
                copy_inner(&e.path(), &to.join(e.file_name()), job, sync, fit, names)?;
                continue;
            };
            // two names can become one
            let there = (0..).map(|i| if i == 0 { free_name(to, &n, false) } else { free_name(to, OsStr::new(&format!("{i} {}", n.to_string_lossy())), false) }).find(|p| p.file_name().is_some_and(|n| !exists(&from.join(n)))).unwrap();
            copy_inner(&e.path(), &there, job, sync, fit, names)?;
            names.push(Step::Moved { from: e.path(), to: from.join(there.file_name().unwrap()) });
        }
        copy_attrs(from, to);
        // a drive without permissions (FAT) says no; the files are what matters
        let _ = fs::set_permissions(to, fs::Permissions::from_mode(m.mode() & 0o777));
        copy_acl(from, to);
        if sync {
            sync_dir(to);
        }
    } else if t.is_file() {
        let mut a = File::open(from)?;
        let mut b = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(to)?;
        const CHUNK: u64 = 16 << 20;
        // half of what it was and half of what it is now would be neither
        let mut tries = if m.len() < 64 << 20 { 3 } else { 2 };
        loop {
            m = a.metadata()?;
            let mut all = 0;
            loop {
                job.check()?;
                let n = io::copy(&mut io::Read::take(&a, CHUNK), &mut &b)?;
                (job.bytes)(n);
                all += n;
                // one that grows as fast as it is read has no end
                if n == 0 || m.len() > 0 && all > m.len() {
                    break;
                }
            }
            let (now, got) = (a.metadata()?, b.metadata()?.len());
            let same = (now.len(), now.mtime(), now.mtime_nsec()) == (m.len(), m.mtime(), m.mtime_nsec());
            // files that the system makes up have no size
            if same && got == m.len() || m.len() == 0 && now.len() == 0 {
                break;
            }
            if same && got < m.len() {
                return Err(io::Error::from(ErrorKind::UnexpectedEof).into());
            }
            tries -= 1;
            if tries == 0 {
                return Err(Fault::Changed);
            }
            io::Seek::rewind(&mut a)?;
            io::Seek::rewind(&mut b)?;
            b.set_len(0)?;
        }
        copy_attrs(from, to);
        let _ = b.set_permissions(fs::Permissions::from_mode(m.mode() & 0o777));
        copy_acl(from, to);
        if sync {
            b.sync_all()?;
        }
    } else {
        return Err(Fault::Special);
    }
    set_times(to, &m);
    Ok(())
}
fn encode(p: &Path) -> String {
    p.as_os_str().as_bytes().iter().map(|&b| if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}
fn decode(s: &str) -> PathBuf {
    let b = s.as_bytes();
    let (mut o, mut i) = (vec![], 0);
    while i < b.len() {
        match (b[i], s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())) {
            (b'%', Some(x)) => {
                o.push(x);
                i += 3;
            }
            (c, _) => {
                o.push(c);
                i += 1;
            }
        }
    }
    OsString::from_vec(o).into()
}
fn uid() -> u32 {
    // SAFETY: getuid has no preconditions and cannot fail.
    unsafe { libc::getuid() }
}
fn make_trash(t: &Path) -> io::Result<()> {
    for d in ["files", "info"] {
        fs::DirBuilder::new().recursive(true).mode(0o700).create(t.join(d))?;
    }
    Ok(())
}

/// Whole trees that belong to the system.
const SYSTEM: &[&str] = &["/bin", "/boot", "/dev", "/etc", "/lib", "/lib32", "/lib64", "/libx32", "/proc", "/root", "/sbin", "/sys", "/usr", "/snap", "/var/lib", "/var/log"];

impl Ops {
    pub fn new(home: PathBuf, trash: PathBuf, standard: Vec<PathBuf>) -> Ops {
        Ops { home, trash, standard, system: SYSTEM, check: true, strict: Arc::default(), fitted: Arc::default() }
    }
    pub fn user() -> Ops {
        let std = ["desktop", "documents", "downloads", "pictures", "music", "videos"].iter().filter_map(|p| crate::system::special(p)).collect();
        Ops { check: crate::config::get(|c| c.check_moves), ..Ops::new(glib::home_dir(), glib::user_data_dir().join("Trash"), std) }
    }

    /// How dangerous it is to rename, move or delete `p`. Only looks at the path.
    pub fn risk(&self, p: &Path) -> Risk {
        let p = real(p);
        let depth = p.components().count();
        if depth <= 2 || self.home.starts_with(&p) || self.trash.starts_with(&p) {
            // "/", anything directly in it, the home folder and what holds it
            return Risk::Never;
        }
        if !p.starts_with(&self.home) && self.system.iter().any(|s| p.starts_with(s)) {
            return Risk::Never;
        }
        // a connected drive or server itself: /media/user/DISK, /run/media/user/DISK,
        // /run/user/1000/gvfs/SERVER
        let mount = |base: &str, n: usize| p.starts_with(base) && depth <= n;
        if mount("/media", 4) || mount("/run", 5) || mount("/mnt", 3) || p.parent().is_some_and(|d| d.file_name() == Some(OsStr::new("gvfs"))) || vault::is_top(&p) || p == vault::root() {
            return Risk::Never;
        }
        if self.standard.contains(&p) {
            return Risk::Careful;
        }
        if let Ok(r) = p.strip_prefix(&self.home) {
            let parts: Vec<_> = r.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
            let deep = match parts[0].as_str() {
                // keys and passwords, at any depth
                ".ssh" | ".gnupg" | ".pki" | ".password-store" => true,
                // settings and data of programs: the folder of each one too
                ".config" => parts.len() <= 2,
                ".local" => parts.len() <= 4 && !p.starts_with(&self.trash),
                s => s.starts_with('.') && parts.len() == 1 && p.is_dir(),
            };
            // a synced folder: what goes here goes from the cloud too
            const SYNCED: &[&str] = &["kdrive", "dropbox", "onedrive", "google drive", "nextcloud", "owncloud", "pcloud", "proton drive", "mega", "megasync", "syncthing"];
            let n = parts[0].to_lowercase();
            if deep || parts.len() == 1 && SYNCED.iter().any(|s| n == *s || n.starts_with(&format!("{s} "))) {
                return Risk::Careful;
            }
        }
        Risk::Normal
    }
    fn allow(&self, p: &Path) -> Res<()> {
        if self.risk(p) == Risk::Never {
            Err(Fault::Protected)
        } else if vault::astray(p) {
            Err(Fault::Closed)
        } else {
            Ok(())
        }
    }
    fn allow_into(&self, dir: &Path) -> Res<()> {
        // the home folder may be filled, though not removed
        self.allow(&dir.join("x"))
    }
    /// The one place that removes for good. Links are removed, not followed.
    /// The name that something called `n` gets in `dir`, if it must be another.
    fn fit(&self, dir: &Path, n: &OsStr) -> Option<OsString> {
        let t = n.to_str().filter(|t| odd(t))?;
        let mut known = self.strict.lock().unwrap();
        if known.as_ref().is_none_or(|k| k.0 != dir) {
            *known = Some((dir.into(), is_strict(dir)));
        }
        known.as_ref().unwrap().1.then(|| tame(t).into())
    }
    /// The same for a name that is about to be given.
    fn fitting(&self, dir: &Path, n: &OsStr) -> OsString {
        let Some(new) = self.fit(dir, n) else { return n.into() };
        self.tell(n, &new);
        new
    }
    fn tell(&self, was: &OsStr, now: &OsStr) {
        self.fitted.lock().unwrap().push((was.to_string_lossy().into(), now.to_string_lossy().into()));
    }
    /// Where `from` arrives when it is brought into `dir`.
    pub fn landing(&self, from: &Path, dir: &Path) -> Option<PathBuf> {
        let n = from.file_name()?;
        Some(dir.join(self.fit(dir, n).as_deref().unwrap_or(n)))
    }
    fn wipe(&self, p: &Path) -> Res<()> {
        self.allow(p)?;
        if p.symlink_metadata()?.is_dir() { fs::remove_dir_all(p)? } else { fs::remove_file(p)? }
        Ok(())
    }

    pub fn new_folder(&self, dir: &Path, name: &str) -> Res<Step> {
        self.allow_into(dir)?;
        Ok(Step::Made { path: placed(dir, &self.fitting(dir, OsStr::new(name)), true, |p| fs::create_dir(p))? })
    }
    pub fn new_file(&self, dir: &Path, name: &str, text: &[u8]) -> Res<Step> {
        self.allow_into(dir)?;
        let put = |p: &Path| {
            let mut f = File::create_new(p)?;
            f.write_all(text).inspect_err(|_| { let _ = fs::remove_file(p); })
        };
        Ok(Step::Made { path: placed(dir, &self.fitting(dir, OsStr::new(name)), false, put)? })
    }
    /// A fresh file with what the template holds: written now, and writable.
    pub fn fill_template(&self, from: &Path, dir: &Path, job: &Job) -> Res<Step> {
        // a template may be a link; the new file is not
        let real = from.canonicalize()?;
        if !real.is_file() {
            return Err(io::Error::from(ErrorKind::InvalidInput).into());
        }
        self.guard(&real, dir)?;
        let tmp = self.copy_temp(&real, dir, job, false)?.0;
        let ready = || {
            let f = File::open(&tmp)?;
            f.set_modified(std::time::SystemTime::now())?;
            f.set_permissions(fs::Permissions::from_mode(f.metadata()?.mode() & 0o777 | 0o600))
        };
        let path = ready().map_err(Fault::from).and_then(|_| Ok(placed(dir, &self.fitting(dir, file_name(from)?), false, |p| rename_new(&tmp, p))?)).inspect_err(|_| self.drop_temp(&tmp))?;
        Ok(Step::Made { path })
    }
    pub fn rename(&self, p: &Path, name: &str) -> Res<Step> {
        self.allow(p)?;
        if !valid_name(name) {
            return Err(io::Error::from(ErrorKind::InvalidInput).into());
        }
        let to = p.with_file_name(self.fitting(p.parent().ok_or(Fault::Protected)?, OsStr::new(name)));
        if to == p {
            return Ok(Step::Moved { from: p.into(), to });
        }
        match rename_new(p, &to) {
            // on drives that ignore case, "a" and "A" are the same file
            Err(e) if e.kind() == ErrorKind::AlreadyExists && p != to && only_case(p, &to) => fs::rename(p, &to)?,
            r => r?,
        }
        Ok(Step::Moved { from: p.into(), to })
    }
    /// Gives many files new names, or changes nothing at all. Names may be
    /// passed from file to file: a becomes b while b becomes a.
    pub fn rename_all(&self, v: &[(PathBuf, String)], job: &Job) -> Result<Vec<Step>, (PathBuf, Fault)> {
        use crate::names::{clashes, Clash};
        let v: Vec<_> = v.iter().map(|(p, n)| (p.clone(), match p.parent() {
            Some(d) if valid_name(n) => self.fitting(d, OsStr::new(n)).to_string_lossy().into_owned(),
            _ => n.clone(),
        })).collect();
        let v: Vec<_> = v.iter().filter(|(p, n)| p.file_name().is_some_and(|f| f.to_string_lossy() != *n)).cloned().collect();
        for ((p, _), c) in v.iter().zip(clashes(&v, |a, b| exists(b) && !only_case(a, b))) {
            match c {
                Some(Clash::Bad) => return Err((p.clone(), io::Error::from(ErrorKind::InvalidInput).into())),
                Some(_) => return Err((p.clone(), io::Error::from(ErrorKind::AlreadyExists).into())),
                None => self.allow(p).map_err(|e| (p.clone(), e))?,
            }
        }
        // what lies inside a folder goes before the folder itself
        let mut dirs: std::collections::BTreeMap<_, Vec<(PathBuf, String)>> = Default::default();
        for x in v {
            let d = x.0.parent().unwrap().to_path_buf();
            dirs.entry((std::cmp::Reverse(d.components().count()), d)).or_default().push(x);
        }
        let mut steps = vec![];
        for v in dirs.into_values() {
            if let Err(e) = self.rename_dir(v, &mut steps, job) {
                // the names go back to what they were
                return Err((e.0, self.give_back(&steps, e.1)));
            }
        }
        Ok(steps)
    }
    fn rename_dir(&self, mut v: Vec<(PathBuf, String)>, steps: &mut Vec<Step>, job: &Job) -> Result<(), (PathBuf, Fault)> {
        use std::collections::HashMap;
        let at: HashMap<PathBuf, usize> = v.iter().enumerate().map(|(i, x)| (x.0.clone(), i)).collect();
        // who waits for the name of each file
        let mut waits: HashMap<usize, usize> = HashMap::new();
        let mut ready = vec![];
        for (i, (p, n)) in v.iter().enumerate() {
            match at.get(&p.with_file_name(n)) {
                Some(j) => drop(waits.insert(*j, i)),
                None => ready.push(i),
            }
        }
        ready.reverse();
        let mut done = vec![false; v.len()];
        let mut next = 0;
        loop {
            while let Some(i) = ready.pop() {
                if job.stop.load(Ordering::Relaxed) {
                    return Err((v[i].0.clone(), Fault::Stopped));
                }
                steps.push(self.rename(&v[i].0, &v[i].1).map_err(|e| (v[i].0.clone(), e))?);
                done[i] = true;
                ready.extend(waits.remove(&i));
            }
            while done.get(next) == Some(&true) {
                next += 1;
            }
            // only circles are left: one file steps aside for a moment
            let Some(x) = v.get_mut(next) else { return Ok(()) };
            let aside = aside_name(x.0.parent().unwrap(), x.0.file_name().unwrap_or_default());
            self.allow(&x.0).and_then(|_| Ok(rename_new(&x.0, &aside)?)).map_err(|e| (x.0.clone(), e))?;
            steps.push(Step::Moved { from: x.0.clone(), to: aside.clone() });
            x.0 = aside;
            ready.extend(waits.remove(&next));
        }
    }
    fn guard(&self, from: &Path, dir: &Path) -> Res<()> {
        self.allow_into(dir)?;
        let full = |p: &Path| p.canonicalize().unwrap_or(p.into());
        if !from.symlink_metadata()?.is_symlink() && full(dir).starts_with(full(from)) {
            return Err(Fault::Inside);
        }
        Ok(())
    }
    /// Copies under a temporary name; leaves nothing behind on failure. Also
    /// gives the names that had to change inside.
    fn copy_temp(&self, from: &Path, dir: &Path, job: &Job, sync: bool) -> Res<(PathBuf, Vec<Step>)> {
        let (tmp, mut names) = (temp_name(dir), vec![]);
        copy_inner(from, &tmp, job, sync, &|n| self.fit(dir, n), &mut names).inspect_err(|_| self.drop_temp(&tmp))?;
        Ok((tmp, names))
    }
    fn tell_all(&self, names: &[Step]) {
        for s in names {
            if let Step::Moved { from, to } = s {
                self.tell(from.file_name().unwrap(), to.file_name().unwrap());
            }
        }
    }
    fn drop_temp(&self, tmp: &Path) {
        if tmp.file_name().is_some_and(passing) && exists(tmp) {
            let _ = self.wipe(tmp);
        }
    }
    pub fn copy(&self, from: &Path, dir: &Path, job: &Job) -> Res<Step> {
        self.guard(from, dir)?;
        let is_dir = from.symlink_metadata()?.is_dir();
        let (tmp, names) = self.copy_temp(from, dir, job, false)?;
        let path = placed(dir, &self.fitting(dir, file_name(from)?), is_dir, |p| rename_new(&tmp, p)).inspect_err(|_| self.drop_temp(&tmp))?;
        self.tell_all(&names);
        Ok(Step::Made { path })
    }
    /// More than one step if names inside had to change: undone last first,
    /// they get their old names once they are back.
    /// `steps` tells what was done also when a later part of it fails.
    pub fn move_to(&self, from: &Path, dir: &Path, steps: &mut Vec<Step>, job: &Job) -> Res<()> {
        self.move_as(from, dir, file_name(from)?, steps, job)
    }
    fn move_as(&self, from: &Path, dir: &Path, name: &OsStr, steps: &mut Vec<Step>, job: &Job) -> Res<()> {
        self.allow(from)?;
        self.guard(from, dir)?;
        let is_dir = from.symlink_metadata()?.is_dir();
        let name = &*self.fitting(dir, name);
        match placed(dir, name, is_dir, |p| rename_new(from, p)) {
            Ok(to) => {
                steps.push(Step::Moved { from: from.into(), to });
                return Ok(());
            }
            Err(e) if e.raw_os_error() == Some(libc::EXDEV) => {}
            Err(e) => return Err(e.into()),
        }
        // another drive: copy, make sure, then remove the original
        let before = looks(from)?;
        let (tmp, names) = self.copy_temp(from, dir, job, true)?;
        let seen = self.sure(from, &tmp, &names, &before, job).inspect_err(|_| self.drop_temp(&tmp))?;
        let to = placed(dir, name, is_dir, |p| rename_new(&tmp, p)).inspect_err(|_| self.drop_temp(&tmp))?;
        self.tell_all(&names);
        // its name has to outlive a power cut before the original goes
        sync_dir(dir);
        moved(from, to, names, self.leave(from, &seen), steps)
    }
    /// Removes the original of a finished move, but nothing that was written to
    /// it since it was compared with the copy.
    fn leave(&self, from: &Path, seen: &Looks) -> Res<()> {
        self.allow(from)?;
        if remove_known(from, seen)? { Err(Fault::Changed) } else { Ok(()) }
    }
    /// Fails unless the copy is all that the original is, and was `before` it
    /// was copied. Gives how the original looked when that was found.
    fn sure(&self, from: &Path, copy: &Path, names: &[Step], before: &Looks, job: &Job) -> Res<Looks> {
        let seen = looks(from)?;
        let time = |l: &Looks, p: &PathBuf| l.get(p).map(|x| (x.0, x.1, x.2));
        if seen.len() != before.len() || seen.keys().any(|p| time(&seen, p) != time(before, p)) {
            return Err(Fault::Changed);
        }
        let never = AtomicBool::new(false);
        let same = weigh(from, &never) == weigh(copy, &never) && census(from) == census(copy) && (!self.check || alike(from, copy, names, job)?);
        if same { Ok(seen) } else { Err(io::Error::other("the copy is not the same as the original, which stays where it is").into()) }
    }
    /// Puts away a folder whose files were all brought elsewhere. It goes to
    /// the trash, so that undoing has where to put them back; `left` are files
    /// that may go with it, as they are there already. A folder with anything
    /// else in it stays.
    pub fn put_away(&self, p: &Path, left: &std::collections::HashSet<PathBuf>, steps: &mut Vec<Step>) -> Res<()> {
        let (mut todo, mut any) = (vec![p.to_path_buf()], false);
        while let Some(d) = todo.pop() {
            for e in fs::read_dir(&d)? {
                let e = e?;
                if e.file_type()?.is_dir() {
                    todo.push(e.path());
                } else if left.contains(&e.path()) {
                    any = true;
                } else {
                    return Ok(());
                }
            }
        }
        match self.trash(p) {
            Ok(s) => steps.push(s),
            // a server without a trash: only folders with nothing in them go
            Err(Fault::NoTrash) if !any => self.wipe(p)?,
            Err(Fault::NoTrash) => {}
            Err(e) => return Err(e),
        }
        Ok(())
    }
    /// Can what lies in this folder go to a trash?
    pub fn has_trash(&self, dir: &Path) -> bool {
        self.trash_for(&dir.join("x")).is_ok()
    }
    /// Brings `from` into `dir` in place of what has its name there. The old
    /// one leaves only when the new one is complete: to the trash, or, with
    /// `for_good`, away. What was done is added to `steps`, also when a later
    /// part of it fails.
    pub fn replace(&self, from: &Path, dir: &Path, copy: bool, for_good: bool, steps: &mut Vec<Step>, job: &Job) -> Res<()> {
        self.guard(from, dir)?;
        let name = &*self.fitting(dir, file_name(from)?);
        let t = dir.join(name);
        self.allow(&t)?;
        if !copy {
            self.allow(from)?;
        }
        // never replace a folder with something from inside it, nor a file with itself
        if real(from).starts_with(real(&t)) {
            return Err(Fault::Inside);
        }
        if !for_good {
            // known before a long copy, not after it
            self.trash_for(&t)?;
        }
        let is_dir = from.symlink_metadata()?.is_dir();
        // The old one steps aside for as long as `put` takes, and comes back
        // if that fails.
        let old = aside_name(dir, name);
        let swap = |new: &Path, steps: &mut Vec<Step>| -> Res<PathBuf> {
            let gone = if for_good { rename_new(&t, &old).map(|_| None)? } else { Some(self.trash(&t)?) };
            match placed(dir, name, is_dir, |p| rename_new(new, p)) {
                Ok(to) => {
                    match gone {
                        Some(s) => steps.push(s),
                        None => self.drop_temp(&old),
                    }
                    Ok(to)
                }
                Err(e) => {
                    Err(match gone {
                        Some(s) => self.give_back(&[s], e.into()),
                        None => step_back(&old, &t, e.into()),
                    })
                }
            }
        };
        if !copy && same_drive(from, dir) {
            // instant, so nothing needs to be made ready first
            match swap(from, steps) {
                Err(Fault::Io(e)) if e.raw_os_error() == Some(libc::EXDEV) => {}
                r => return r.map(|to| steps.push(Step::Moved { from: from.into(), to })),
            }
        }
        let before = if copy { Looks::default() } else { looks(from)? };
        let (new, names) = self.copy_temp(from, dir, job, true)?;
        let ready = || if copy { Ok(Looks::default()) } else { self.sure(from, &new, &names, &before, job) };
        let (to, seen) = ready().and_then(|s| Ok((swap(&new, steps)?, s))).inspect_err(|_| self.drop_temp(&new))?;
        self.tell_all(&names);
        if copy {
            steps.push(Step::Made { path: to });
        } else {
            sync_dir(dir);
            moved(from, to, names, self.leave(from, &seen), steps)?;
        }
        Ok(())
    }
    /// Deletes for good.
    pub fn delete(&self, p: &Path) -> Res<()> {
        let info = self.info_of(p);
        self.wipe(p)?;
        // in the trash, the note about the file goes too
        if let Some(i) = info {
            let _ = fs::remove_file(i);
        }
        Ok(())
    }

    // ---- archives ----

    /// Packs files into a new archive in `dir`.
    pub fn pack(&self, files: &[PathBuf], dir: &Path, name: &str, kind: pack::Kind, pw: Option<&str>, job: &Job) -> Res<Step> {
        self.allow_into(dir)?;
        if !valid_name(name) {
            return Err(io::Error::from(ErrorKind::InvalidInput).into());
        }
        let name = &*self.fitting(dir, OsStr::new(name)).to_string_lossy().into_owned();
        let tmp = temp_name(dir);
        let made = || -> Res<PathBuf> {
            let f = fs::OpenOptions::new().write(true).read(true).create_new(true).open(&tmp)?;
            pack::create(files, &f, kind, pw, job)?;
            f.sync_all()?;
            // "a.tar (2).gz" would no longer say what it is
            let stem = name.strip_suffix(&format!(".{}", kind.ext())).unwrap_or(name);
            for n in 1..10_000 {
                let to = dir.join(if n == 1 { name.to_string() } else { format!("{stem} ({n}).{}", kind.ext()) });
                match rename_new(&tmp, &to) {
                    Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                    r => return Ok(r.map(|_| to)?),
                }
            }
            Err(io::Error::from(ErrorKind::AlreadyExists).into())
        };
        Ok(Step::Made { path: made().inspect_err(|_| self.drop_temp(&tmp))? })
    }
    /// Does the locked archive hold these files, all of them and just as they are?
    pub fn holds(&self, zip: &Path, files: &[PathBuf], pw: &str, job: &Job) -> Res<bool> {
        let (mut seen, mut same) = (std::collections::HashSet::new(), true);
        pack::walk(zip, true, Some(pw), job, &mut |i, r| {
            let mut c = i.path.components();
            let top = c.next().map(|c| c.as_os_str());
            let rest = c.as_path();
            same = match files.iter().find(|f| f.file_name() == top) {
                None => false,
                Some(f) => {
                    let p = if rest.as_os_str().is_empty() { f.clone() } else { f.join(rest) };
                    let m = p.symlink_metadata()?;
                    let ok = match &i.what {
                        pack::What::Dir => m.is_dir(),
                        pack::What::File => i.locked && m.is_file() && same_stream(File::open(&p)?, r)?,
                        pack::What::Link(t) => m.is_symlink() && fs::read_link(&p)? == *t,
                        _ => false,
                    };
                    ok && seen.insert(p)
                }
            };
            Ok(same)
        })?;
        fn all(p: &Path, seen: &std::collections::HashSet<PathBuf>) -> Res<bool> {
            if !seen.contains(p) {
                return Ok(false);
            }
            if p.symlink_metadata()?.is_dir() {
                for e in fs::read_dir(p)? {
                    if !all(&e?.path(), seen)? {
                        return Ok(false);
                    }
                }
            }
            Ok(true)
        }
        for f in files {
            same = same && all(f, &seen)?;
        }
        Ok(same)
    }
    /// Writes a line into the folder of a vault, or takes it out if it is empty.
    pub fn set_hint(&self, vault: &Path, name: &str, text: &str) -> Res<()> {
        self.allow_into(vault)?;
        let to = vault.join(name);
        if text.is_empty() {
            return match fs::remove_file(&to) {
                Err(e) if e.kind() != ErrorKind::NotFound => Err(e.into()),
                _ => Ok(()),
            };
        }
        let tmp = temp_name(vault);
        fs::write(&tmp, format!("{text}\n")).and_then(|_| fs::rename(&tmp, &to)).inspect_err(|_| self.drop_temp(&tmp))?;
        Ok(())
    }
    /// An empty folder for `name` in `root`, to show a vault's files in.
    pub fn mount_point(&self, root: &Path, name: &OsStr) -> Res<PathBuf> {
        fs::DirBuilder::new().recursive(true).mode(0o700).create(root)?;
        // what a vault that closed by itself left behind
        self.drop_mount_point(&root.join(name));
        Ok(placed(root, name, true, |p| fs::DirBuilder::new().mode(0o700).create(p))?)
    }
    /// Removes it again; only if it is empty and nothing is shown in it.
    pub fn drop_mount_point(&self, p: &Path) {
        let _ = fs::remove_dir(p);
    }
    /// Takes an archive apart in `dir`. Several things at its top get a folder
    /// of their own, one thing does not. With `only`, those items alone, side
    /// by side. Also returns the names that led outside and were left out.
    pub fn unpack(&self, file: &Path, only: &[PathBuf], dir: &Path, pw: Option<&str>, job: &Job) -> Res<(Vec<Step>, Vec<String>)> {
        self.allow_into(dir)?;
        let tmp = temp_name(dir);
        fs::DirBuilder::new().mode(0o700).create(&tmp)?;
        let made = || -> Res<(Vec<Step>, Vec<String>)> {
            let bad = self.pour(file, only, &tmp, pw, job)?;
            let top: Vec<_> = fs::read_dir(&tmp)?.collect::<Result<_, _>>()?;
            if top.is_empty() {
                return Err(if bad.is_empty() { Fault::Archive(String::new()) } else { Fault::Outside });
            }
            if top.len() == 1 || !only.is_empty() {
                let mut steps = vec![];
                for t in top {
                    let from = t.path();
                    steps.push(Step::Made { path: placed(dir, &t.file_name(), t.file_type()?.is_dir(), |p| rename_new(&from, p))? });
                }
                self.drop_temp(&tmp);
                return Ok((steps, bad));
            }
            let name = file.file_name().map(|n| pack::stem(&n.to_string_lossy()).to_string()).unwrap_or_default();
            open_up(&tmp);
            Ok((vec![Step::Made { path: placed(dir, &self.fitting(dir, OsStr::new(&name)), true, |p| rename_new(&tmp, p))? }], bad))
        };
        made().inspect_err(|_| self.drop_temp(&tmp))
    }
    /// Writes the contents of an archive into the new, empty folder `to`.
    fn pour(&self, file: &Path, only: &[PathBuf], to: &Path, pw: Option<&str>, job: &Job) -> Res<Vec<String>> {
        // links come last, so that nothing is ever written through one
        let (mut links, mut same, mut dirs) = (vec![], vec![], vec![]);
        let mut since = 0u64;
        // whose file is where, and what found no place
        let mut whose: std::collections::HashMap<u64, u64> = Default::default();
        let key = std::hash::RandomState::new();
        let mark = |p: &Path| std::hash::BuildHasher::hash_one(&key, p);
        let mut odd = vec![];
        let told = std::cell::RefCell::new(std::collections::HashSet::new());
        let fit = |p: &Path| -> PathBuf {
            let mut at = to.to_path_buf();
            for n in p.iter() {
                let new = self.fit(to, n);
                if let Some(new) = &new {
                    if told.borrow_mut().insert(at.join(new)) {
                        self.tell(n, new);
                    }
                }
                at.push(new.as_deref().unwrap_or(n));
            }
            at
        };
        // what was picked loses the folders it lay in
        let place = |p: &Path| {
            if only.is_empty() {
                return Some(fit(p));
            }
            let o = only.iter().find(|o| p.starts_with(o))?;
            Some(fit(p.strip_prefix(o.parent()?).ok()?))
        };
        let bad = pack::walk(file, true, pw, job, &mut |i, r| {
            let Some(mut at) = place(&i.path) else { return Ok(true) };
            // one name for a file and for a folder: the first one stays
            let is_file = |p: &Path| p.symlink_metadata().is_ok_and(|m| !m.is_dir());
            let over = at.ancestors().skip(1).take_while(|p| *p != to).any(is_file);
            if over || match i.what { pack::What::Dir => is_file(&at), pack::What::File => at.is_dir(), _ => false } {
                odd.push(i.path.to_string_lossy().into_owned());
                return Ok(true);
            }
            if let Some(d) = at.parent() {
                fs::create_dir_all(d)?;
            }
            match &i.what {
                pack::What::Dir => {
                    fs::create_dir_all(&at)?;
                    dirs.push((at, i.mtime));
                }
                pack::What::Link(t) => links.push((at, t.clone(), i.mtime)),
                pack::What::Same(p) => same.push((at, p.clone(), i.mtime)),
                pack::What::Other => {}
                pack::What::File => {
                    if exists(&at) {
                        if whose.get(&mark(&at)) == Some(&mark(&i.path)) {
                            // a name that comes twice: the later one counts
                            self.wipe(&at)?;
                        } else {
                            // two names that are one on this drive
                            at = free_name(at.parent().unwrap_or(to), at.file_name().unwrap_or_default(), false);
                        }
                    }
                    whose.insert(mark(&at), mark(&i.path));
                    let f = fs::OpenOptions::new().write(true).create_new(true).mode(if i.run { 0o777 } else { 0o666 }).open(&at)?;
                    let mut b = vec![0u8; 1 << 18];
                    loop {
                        job.check()?;
                        let n = r.read(&mut b)?;
                        if n == 0 {
                            break;
                        }
                        io::Write::write_all(&mut &f, &b[..n])?;
                        // a small file can hold endless zeros: stop while the
                        // drive still has room to work with
                        since += n as u64;
                        if since > 64 << 20 {
                            since = 0;
                            if free_space(to).is_some_and(|f| f < 300 << 20) {
                                return Err(Fault::NoSpace);
                            }
                        }
                    }
                    set_mtime(&at, i.mtime);
                }
            }
            Ok(true)
        });
        // a stop inside a read arrives as an interrupted one
        let mut bad = match bad {
            Err(Fault::Io(e)) if e.kind() == ErrorKind::Interrupted => return Err(Fault::Stopped),
            r => r?,
        };
        bad.extend(odd);
        for (at, p, t) in same {
            if let Some(src) = place(&p).filter(|s| s.is_file() && !exists(&at)) {
                fs::copy(src, &at)?;
                set_mtime(&at, t);
            }
        }
        for (at, t, time) in links {
            if !exists(&at) {
                std::os::unix::fs::symlink(t, &at)?;
                set_mtime(&at, time);
            }
        }
        for (at, t) in dirs.iter().rev() {
            set_mtime(at, *t);
        }
        Ok(bad)
    }
    /// A copy to look at of things inside an archive, in Klasor's own cache.
    pub fn glance(&self, file: &Path, only: &[PathBuf], cache: &Path, pw: Option<&str>, job: &Job) -> Res<Vec<PathBuf>> {
        fs::DirBuilder::new().recursive(true).mode(0o700).create(cache)?;
        let dir = temp_name(cache);
        let dir = dir.with_file_name(format!("{}-{}", dir.file_name().unwrap().to_string_lossy().trim_start_matches(".klasor-part-"), glib::real_time()));
        fs::DirBuilder::new().mode(0o700).create(&dir)?;
        let (steps, _) = self.unpack(file, only, &dir, pw, job)?;
        let v: Vec<PathBuf> = steps.into_iter().filter_map(|s| if let Step::Made { path } = s { Some(path) } else { None }).collect();
        for p in v.iter().filter(|p| p.is_file()) {
            // read-only, so that a program warns before changes that would be lost
            let _ = fs::set_permissions(p, fs::Permissions::from_mode(0o400));
        }
        Ok(v)
    }
    /// Gives an original that was left aside its name again, or one beside it.
    pub fn bring_back(&self, l: &Left) -> Res<Step> {
        let (Some(was), Some(dir)) = (&l.was, l.path.parent()) else { return self.trash(&l.path) };
        self.allow(&l.path)?;
        let is_dir = l.path.symlink_metadata()?.is_dir();
        Ok(Step::Moved { from: l.path.clone(), to: placed(dir, was, is_dir, |p| rename_new(&l.path, p))? })
    }
    /// Removes such copies after two days.
    pub fn forget_glances(&self, cache: &Path) {
        for d in fs::read_dir(cache).into_iter().flatten().flatten() {
            let old = d.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|e| e.as_secs() > 2 * 24 * 3600));
            if old {
                let _ = self.wipe(&d.path());
            }
        }
    }

    // ---- trash, following the freedesktop.org specification ----

    fn info_of(&self, file: &Path) -> Option<PathBuf> {
        let files = file.parent()?;
        let root = files.parent()?;
        let ours = root == self.trash || root.file_name()?.to_str()?.starts_with(".Trash-") || root.parent()?.file_name()? == ".Trash";
        if files.file_name()? != "files" || !ours {
            return None;
        }
        let mut n = file.file_name()?.to_os_string();
        n.push(".trashinfo");
        Some(root.join("info").join(n))
    }
    /// Is this folder the contents of a trash can?
    pub fn is_trash(&self, dir: &Path) -> bool {
        self.info_of(&dir.join("x")).is_some()
    }
    /// Where the deleted files of a drive are, if it has any.
    pub fn trash_in(&self, top: &Path) -> Option<PathBuf> {
        Some(top.join(format!(".Trash-{}/files", uid()))).filter(|p| fs::read_dir(p).is_ok_and(|mut d| d.next().is_some()))
    }
    /// The trash for a file, and the top folder that its notes are relative to.
    fn trash_for(&self, p: &Path) -> Res<(PathBuf, Option<PathBuf>)> {
        let dir = p.parent().ok_or(Fault::Protected)?;
        let dev = dir.metadata()?.dev();
        make_trash(&self.trash)?;
        if device(&self.trash) == Some(dev) {
            return Ok((self.trash.clone(), None));
        }
        let mut top = dir.canonicalize()?;
        if top.components().any(|c| c.as_os_str() == "gvfs") {
            return Err(Fault::NoTrash);
        }
        while let Some(up) = top.parent().filter(|u| device(u) == Some(dev)) {
            top = up.into();
        }
        // the shared .Trash counts only with the sticky bit, as the spec asks
        let shared = top.join(".Trash");
        if shared.symlink_metadata().is_ok_and(|m| m.is_dir() && m.mode() & 0o1000 != 0) {
            let t = shared.join(uid().to_string());
            if make_trash(&t).is_ok() {
                return Ok((t, Some(top)));
            }
        }
        let t = top.join(format!(".Trash-{}", uid()));
        if t.symlink_metadata().is_ok_and(|m| m.is_symlink()) || make_trash(&t).is_err() {
            return Err(Fault::NoTrash);
        }
        Ok((t, Some(top)))
    }
    pub fn trash(&self, p: &Path) -> Res<Step> {
        self.allow(p)?;
        p.symlink_metadata()?;
        let (t, top) = self.trash_for(p)?;
        let full = real(p);
        let shown = top.as_ref().and_then(|t| full.strip_prefix(t).ok()).unwrap_or(&full);
        let when = glib::DateTime::now_local().and_then(|d| d.format("%Y-%m-%dT%H:%M:%S")).map(|s| s.to_string()).unwrap_or_default();
        let note = format!("[Trash Info]\nPath={}\nDeletionDate={when}\n", encode(shown));
        for n in 1..100_000u32 {
            let mut name = OsString::from(if n == 1 { String::new() } else { format!("{n}.") });
            name.push(file_name(p)?);
            let mut i = name.clone();
            i.push(".trashinfo");
            let (info, file) = (t.join("info").join(i), t.join("files").join(name));
            // the note comes first and claims the name
            match fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&info) {
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.into()),
                Ok(mut f) => io::Write::write_all(&mut f, note.as_bytes())?,
            }
            let Err(e) = rename_new(p, &file) else { return Ok(Step::Trashed { from: full, file }) };
            let _ = fs::remove_file(&info);
            match e.kind() {
                ErrorKind::AlreadyExists => continue,
                ErrorKind::CrossesDevices => return Err(Fault::NoTrash),
                _ => return Err(e.into()),
            }
        }
        Err(Fault::NoTrash)
    }
    /// Where a file in the trash came from, and when it was deleted.
    pub fn origin(&self, file: &Path) -> Option<(PathBuf, String)> {
        let info = self.info_of(file)?;
        let s = fs::read_to_string(&info).ok()?;
        let get = |k: &str| s.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix('='));
        let mut p = decode(get("Path")?);
        if !p.is_absolute() {
            let t = info.parent()?.parent()?.parent()?;
            p = if t.file_name().is_some_and(|n| n == ".Trash") { t.parent()? } else { t }.join(p);
        }
        Some((p, get("DeletionDate").unwrap_or("").into()))
    }
    pub fn restore(&self, file: &Path, job: &Job) -> Res<Step> {
        let (to, _) = self.origin(file).ok_or(io::Error::from(ErrorKind::NotFound))?;
        let info = self.info_of(file);
        let dir = to.parent().ok_or(Fault::Protected)?;
        self.allow_into(dir)?;
        fs::create_dir_all(dir)?;
        // from the trash it was in, on whichever drive, its place is the last step
        let mut s = vec![];
        self.move_as(file, dir, file_name(&to)?, &mut s, job)?;
        let s = s.pop().ok_or(Fault::NoTrash)?;
        if let Some(i) = info {
            let _ = fs::remove_file(i);
        }
        Ok(s)
    }

    /// Changes who may do what with `p`, and with all that is in it if `deep`.
    /// Links are left alone, and so are other drives connected inside.
    pub fn grant(&self, p: &Path, g: &Grant, deep: bool, job: &Job, steps: &mut Vec<Step>) -> Vec<(PathBuf, Fault)> {
        let mut bad = vec![];
        let r = job.check().and_then(|_| self.allow(p)).and_then(|_| {
            let m = p.symlink_metadata()?;
            if m.is_symlink() {
                return Ok(None);
            }
            let was = m.mode() & 0o7777;
            steps.extend(self.set_mode(p, was, g.on(was, m.is_dir()))?);
            Ok((deep && m.is_dir()).then_some(m.dev()))
        });
        let dev = match r {
            Ok(Some(d)) => d,
            Ok(None) => return bad,
            Err(e) => return vec![(p.into(), e)],
        };
        match fs::read_dir(p) {
            Ok(d) => {
                // running is for the one file that was meant
                let inner = Grant { run: None, ..*g };
                for x in d.flatten().filter(|x| x.metadata().is_ok_and(|m| m.dev() == dev)) {
                    bad.extend(self.grant(&x.path(), &inner, true, job, steps));
                    if job.stop.load(Ordering::Relaxed) {
                        break;
                    }
                }
            }
            Err(e) => bad.push((p.into(), e.into())),
        }
        bad
    }
    /// Writes these tags on a file or folder. Nothing in it changes, so this
    /// is allowed everywhere. Where the drive has no room for them, or the
    /// file belongs to someone else, only the index has them.
    pub fn tag(&self, p: &Path, now: &[String]) -> Res<Option<Step>> {
        let link = p.symlink_metadata()?.is_symlink();
        let was = crate::tags::read(p, link);
        if was == now {
            return Ok(None);
        }
        if !link && !crate::system::is_far(p) {
            let (c, s) = (cstr(p)?, now.join(","));
            // SAFETY: valid strings, and as many bytes as are told.
            let r = unsafe {
                if now.is_empty() { libc::removexattr(c.as_ptr(), crate::tags::ATTR.as_ptr()) } else { libc::setxattr(c.as_ptr(), crate::tags::ATTR.as_ptr(), s.as_ptr().cast(), s.len(), 0) }
            };
            let e = io::Error::last_os_error();
            // old ones that cannot be changed would come back
            if r != 0 && crate::tags::on_itself(p) {
                return Err(e.into());
            }
        }
        crate::tags::note(p, now);
        Ok(Some(Step::Tags { path: p.into(), was, now: now.into() }))
    }
    fn set_mode(&self, p: &Path, was: u32, now: u32) -> Res<Option<Step>> {
        self.allow(p)?;
        if was == now {
            return Ok(None);
        }
        fs::set_permissions(p, fs::Permissions::from_mode(now))?;
        // some drives agree and change nothing
        if p.symlink_metadata()?.mode() & 0o777 != now & 0o777 {
            return Err(Fault::NoModes);
        }
        Ok(Some(Step::Mode { path: p.into(), was, now }))
    }

    /// Takes back steps, last first. Returns what takes the undo back in
    /// turn, and what could not be undone.
    pub fn undo(&self, steps: &[Step], job: &Job) -> (Vec<Step>, Vec<(PathBuf, Fault)>) {
        let (mut done, mut bad) = (vec![], vec![]);
        for s in steps.iter().rev() {
            let one = |s: Step| vec![s];
            let (at, r) = match s {
                Step::Moved { from, to } => (to, self.back(to, from, &mut done, job).map(|_| vec![])),
                // possibly changed since it was made, so it is not destroyed
                Step::Made { path } => (path, self.trash(path).map(one)),
                Step::Mode { path, was, now } => (path, self.set_mode(path, *now, *was).map(|_| one(Step::Mode { path: path.clone(), was: *now, now: *was }))),
                Step::Tags { path, was, .. } => (path, self.tag(path, was).map(|s| s.unwrap_or_else(|| Step::Tags { path: path.clone(), was: was.clone(), now: was.clone() })).map(one)),
                Step::Trashed { from, file } => (from, self.restore(file, job).inspect(|s| crate::tags::follow(std::slice::from_ref(s))).map(|s| match s {
                    Step::Moved { to, .. } => one(Step::Made { path: to }),
                    s => one(s),
                })),
            };
            match r {
                Ok(s) => done.extend(s),
                Err(e) => bad.push((at.clone(), e)),
            }
        }
        (done, bad)
    }
    /// Undoes the first part of something that then failed with `e`. Names that
    /// were taken in the meantime are not passed over in silence.
    fn give_back(&self, steps: &[Step], e: Fault) -> Fault {
        let (done, bad) = self.undo(steps, &Job { stop: &AtomicBool::new(false), bytes: &|_| {} });
        let was = |p: &PathBuf| steps.iter().any(|s| matches!(s, Step::Moved { from, .. } | Step::Trashed { from, .. } if from == p));
        let mut lost: Vec<PathBuf> = done.into_iter().filter_map(|s| match s {
            Step::Moved { to, .. } | Step::Made { path: to } if !was(&to) => Some(to),
            _ => None,
        }).collect();
        for (p, _) in bad {
            lost.push(steps.iter().find_map(|s| match s { Step::Trashed { from, file } if *from == p => Some(file.clone()), _ => None }).unwrap_or(p));
        }
        lost.retain(|p| exists(p));
        if lost.is_empty() { e } else { Fault::Astray(Box::new(e), lost) }
    }
    fn back(&self, now: &Path, was: &Path, done: &mut Vec<Step>, job: &Job) -> Res<()> {
        let dir = was.parent().ok_or(Fault::Protected)?;
        self.allow_into(dir)?;
        fs::create_dir_all(dir)?;
        self.move_as(now, dir, file_name(was)?, done, job)
    }
}
/// What had stepped aside as `old` is `t` again, after `e` went wrong. If
/// another program took that name, it gets one beside it and `e` tells.
fn step_back(old: &Path, t: &Path, e: Fault) -> Fault {
    let is_dir = old.symlink_metadata().is_ok_and(|m| m.is_dir());
    match (t.parent(), t.file_name()) {
        (Some(d), Some(n)) => match placed(d, n, is_dir, |p| rename_new(old, p)) {
            Ok(p) if p == t => e,
            Ok(p) => Fault::Astray(Box::new(e), vec![p]),
            Err(_) => Fault::Astray(Box::new(e), vec![old.into()]),
        },
        _ => e,
    }
}
/// Notes a move to another drive. If the original could not be removed (`gone`)
/// both exist, which is safe, and undo has to know what is where.
fn moved(from: &Path, to: PathBuf, names: Vec<Step>, gone: Res<()>, steps: &mut Vec<Step>) -> Res<()> {
    match &gone {
        Ok(()) => {
            steps.extend(names);
            steps.push(Step::Moved { from: from.into(), to });
        }
        // the original is whole, so what came of this is a copy
        Err(_) if exists(from) && census(from) == census(&to) => steps.push(Step::Made { path: to }),
        // part of it is gone: undo brings the whole one back beside the rest
        Err(_) => steps.push(Step::Moved { from: from.into(), to }),
    }
    gone
}
/// Do the two names differ only in case and belong to one file?
fn only_case(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
        && matches!((a.symlink_metadata(), b.symlink_metadata()), (Ok(x), Ok(y)) if x.ino() == y.ino() && x.dev() == y.dev() && x.nlink() == 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// Each test works in a temporary folder of its own, which holds its
    /// home and its trash too. Real folders are only ever asked about.
    struct T {
        dir: tempfile::TempDir,
        o: Ops,
    }
    impl T {
        fn new() -> T {
            let dir = tempfile::tempdir().unwrap();
            let h = dir.path().canonicalize().unwrap().join("home");
            fs::create_dir(&h).unwrap();
            fs::create_dir(dir.path().join("w")).unwrap();
            T { o: Ops::new(h.clone(), h.join(".local/share/Trash"), vec![h.join("Documents")]), dir }
        }
        fn w(&self) -> PathBuf {
            self.dir.path().canonicalize().unwrap().join("w")
        }
        fn p(&self, s: &str) -> PathBuf {
            self.w().join(s)
        }
        fn put(&self, s: &str, body: &str) -> PathBuf {
            let p = self.p(s);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, body).unwrap();
            p
        }
        fn dir(&self, s: &str) -> PathBuf {
            fs::create_dir_all(self.p(s)).unwrap();
            self.p(s)
        }
        fn notes(&self) -> usize {
            fs::read_dir(self.o.trash.join("info")).map_or(0, |d| d.count())
        }
    }
    #[test]
    fn tags_go_along() {
        let t = T::new();
        let a = t.put("d/מכתב.txt", "x");
        let (one, two) = (vec!["חשוב".to_string()], vec!["חשוב".to_string(), "Done".into()]);
        let s1 = t.o.tag(&a, &one).unwrap().unwrap();
        assert!(t.o.tag(&a, &one).unwrap().is_none());
        let s2 = t.o.tag(&a, &two).unwrap().unwrap();
        assert_eq!(crate::tags::of(&a), two);
        let kept = crate::tags::on_itself(&a);
        // a folder gets a new name, then its file goes to the trash and back
        let m = t.o.rename(&t.p("d"), "e").unwrap();
        crate::tags::follow(&[m]);
        let b = t.p("e/מכתב.txt");
        assert_eq!((crate::tags::of(&b), crate::tags::of(&a)), (two.clone(), vec![]));
        let x = t.o.trash(&b).unwrap();
        crate::tags::follow(std::slice::from_ref(&x));
        assert_eq!(crate::tags::of(&b), Vec::<String>::new());
        assert!(t.o.undo(&[x], &go()).1.is_empty());
        assert_eq!(crate::tags::of(&b), two);
        if kept {
            let c = t.o.copy(&t.p("e"), &t.dir("dst"), &go()).unwrap();
            assert_eq!(crate::tags::of(&at(&c).join("מכתב.txt")), two, "a copy has them too");
        }
        // an app that saves a new file in the old one's place
        fs::remove_file(&b).unwrap();
        fs::write(&b, "y").unwrap();
        assert_eq!(crate::tags::of(&b), two);
        let at = |s: &Step| match s { Step::Tags { was, now, .. } => Step::Tags { path: b.clone(), was: was.clone(), now: now.clone() }, _ => panic!() };
        let (back, bad) = t.o.undo(&[at(&s1), at(&s2)], &go());
        assert!(bad.is_empty() && crate::tags::of(&b).is_empty() && !crate::tags::on_itself(&b));
        t.o.undo(&back, &go());
        assert_eq!(crate::tags::of(&b), two);
    }
    #[test]
    fn who_may_do_what() {
        let g = |who, run| Grant { who, run };
        let own = [Some(2), Some(1), Some(0)];
        assert_eq!(g(own, None).on(0o777, false), 0o750);
        assert_eq!(g(own, None).on(0o600, false), 0o640);
        assert_eq!(g(own, None).on(0o4600, true), 0o4750);
        assert_eq!(g([None; 3], Some(true)).on(0o640, false), 0o750);
        assert_eq!(g([None; 3], Some(false)).on(0o755, false), 0o644);
        assert_eq!(g([None; 3], Some(true)).on(0o600, true), 0o600);

        let t = T::new();
        t.put("d/in/a.txt", "x");
        let run = t.put("d/run.sh", "x");
        fs::set_permissions(&run, fs::Permissions::from_mode(0o755)).unwrap();
        let out = t.put("out.txt", "x");
        std::os::unix::fs::symlink(&out, t.p("d/link")).unwrap();
        let mode = |s: &str| t.p(s).metadata().unwrap().mode() & 0o777;
        let before = (all(&t.p("d")), mode("d"), mode("out.txt"));
        let job = Job { stop: &AtomicBool::new(false), bytes: &|_| {} };
        let mut steps = vec![];
        assert!(t.o.grant(&t.p("d"), &g([Some(2), Some(0), Some(0)], None), true, &job, &mut steps).is_empty());
        assert_eq!(["d", "d/in", "d/in/a.txt", "d/run.sh"].map(mode), [0o700, 0o700, 0o600, 0o700]);
        // a link does not lead the change out
        assert_eq!(mode("out.txt"), before.2);
        let (again, bad) = t.o.undo(&steps, &job);
        assert!(bad.is_empty());
        assert_eq!((all(&t.p("d")), mode("d"), mode("out.txt")), before);
        assert!(t.o.undo(&again, &job).1.is_empty());
        assert_eq!(mode("d"), 0o700);
        let home = t.o.home.clone();
        assert!(matches!(&t.o.grant(&home, &g(own, None), true, &job, &mut vec![])[..], [(_, Fault::Protected)]));
        assert!(matches!(&t.o.grant(Path::new("/etc/hosts"), &g(own, None), false, &job, &mut vec![])[..], [(_, Fault::Protected)]));
    }
    /// Everything below a folder: names, contents, links, modes and times.
    fn all(p: &Path) -> BTreeMap<PathBuf, String> {
        fn go(p: &Path, b: &Path, o: &mut BTreeMap<PathBuf, String>) {
            for e in fs::read_dir(p).unwrap().flatten() {
                let (x, m) = (e.path(), e.path().symlink_metadata().unwrap());
                let k = x.strip_prefix(b).unwrap().to_path_buf();
                if m.is_symlink() {
                    o.insert(k, format!("-> {}", fs::read_link(&x).unwrap().display()));
                } else if m.is_dir() {
                    o.insert(k, format!("dir {:o}", m.mode() & 0o777));
                    go(&x, b, o);
                } else {
                    o.insert(k, format!("{:o} {} {}", m.mode() & 0o777, m.mtime(), fs::read_to_string(&x).unwrap()));
                }
            }
        }
        let mut o = BTreeMap::new();
        go(p, p, &mut o);
        o
    }
    static NO: AtomicBool = AtomicBool::new(false);
    fn go() -> Job<'static> {
        Job { stop: &NO, bytes: &|_| {} }
    }
    fn at(s: &Step) -> &Path {
        match s {
            Step::Made { path } | Step::Mode { path, .. } | Step::Tags { path, .. } => path,
            Step::Moved { to, .. } => to,
            Step::Trashed { file, .. } => file,
        }
    }
    fn name(s: &Step) -> &str {
        at(s).file_name().unwrap().to_str().unwrap()
    }
    fn sample(t: &T) -> PathBuf {
        t.put("src/תיקייה/פרק 1.docx", "one");
        let x = t.put("src/תיקייה/עמוק/run.sh", "two");
        fs::set_permissions(&x, fs::Permissions::from_mode(0o750)).unwrap();
        std::os::unix::fs::symlink("פרק 1.docx", t.p("src/תיקייה/link")).unwrap();
        std::os::unix::fs::symlink("/nowhere", t.p("src/תיקייה/broken")).unwrap();
        t.p("src/תיקייה")
    }

    /// Asks only; nothing here can change a file.
    #[test]
    fn what_is_protected() {
        let h = Path::new("/home/idan");
        let o = Ops::new(h.into(), h.join(".local/share/Trash"), vec![h.join("Documents"), h.join("Pictures")]);
        let is = |p: &str| o.risk(Path::new(p));
        for p in ["/", "/home", "/home/idan", "/usr", "/usr/bin/ls", "/etc/passwd", "/boot/x", "/var", "/var/lib/dpkg", "/opt", "/tmp", "/media", "/media/idan/USB", "/run/media/idan/USB", "/mnt/disk", "/home/idan/.local", "/home/idan/.local/share", "/home/idan/.local/share/Trash"] {
            assert_eq!(is(p), Risk::Never, "{p}");
        }
        for p in ["Documents", "Pictures", ".ssh/id_ed25519", ".gnupg", ".config", ".config/klasor", ".local/bin", ".local/share/fonts", "kDrive", "Dropbox (old)", "OneDrive"] {
            assert_eq!(is(&format!("/home/idan/{p}")), Risk::Careful, "{p}");
        }
        for p in ["/home/idan/notes.txt", "/home/idan/Documents/a", "/home/idan/kDrive/תרגומים", "/home/idan/.config/app/settings.json", "/home/idan/.local/share/Trash/files/a", "/media/idan/USB/a", "/opt/mine/a", "/home/idan/megaphone.mp3"] {
            assert_eq!(is(p), Risk::Normal, "{p}");
        }
    }
    #[test]
    fn protection_sees_through_links_and_dots() {
        let t = T::new();
        std::os::unix::fs::symlink(t.dir.path(), t.p("way")).unwrap();
        assert_eq!(t.o.risk(&t.p("way/home")), Risk::Never);
        fs::create_dir(t.o.home.join("Documents")).unwrap();
        assert_eq!(t.o.risk(&t.p("way/home/Documents")), Risk::Careful);
        assert_eq!(t.o.risk(&t.p("../home")), Risk::Never);
        // the link itself is an ordinary thing
        assert_eq!(t.o.risk(&t.p("way")), Risk::Normal);
    }
    #[test]
    fn copy_is_exact_and_never_overwrites() {
        let t = T::new();
        let src = sample(&t);
        let d = t.dir("dst");
        let a = t.o.copy(&src, &d, &go()).unwrap();
        assert_eq!(all(&src), all(at(&a)));
        assert_eq!(name(&t.o.copy(&src, &d, &go()).unwrap()), "תיקייה (2)");
        let f = t.put("dst/a.tar.gz", "old");
        assert_eq!(name(&t.o.copy(&t.put("src/a.tar.gz", "new"), &d, &go()).unwrap()), "a (2).tar.gz");
        assert_eq!(fs::read_to_string(f).unwrap(), "old");
        // into its own folder: a second copy
        assert_eq!(name(&t.o.copy(&t.p("src/a.tar.gz"), &t.p("src"), &go()).unwrap()), "a (2).tar.gz");
        assert!(!all(&t.w()).keys().any(|k| k.to_string_lossy().contains("klasor-part")));
    }
    #[test]
    fn new_files_take_free_names() {
        let t = T::new();
        let d = t.dir("dst");
        let old = t.put("tpl/דוח.txt", "תבנית");
        fs::set_permissions(&old, fs::Permissions::from_mode(0o444)).unwrap();
        File::open(&old).unwrap().set_modified(std::time::UNIX_EPOCH).unwrap();
        std::os::unix::fs::symlink(&old, t.p("tpl/קישור.txt")).unwrap();
        assert_eq!(name(&t.o.new_file(&d, "a.txt", b"x").unwrap()), "a.txt");
        assert_eq!(name(&t.o.new_file(&d, "a.txt", b"y").unwrap()), "a (2).txt");
        assert_eq!(fs::read(d.join("a.txt")).unwrap(), b"x");
        for (from, to) in [("דוח.txt", "דוח.txt"), ("דוח.txt", "דוח (2).txt"), ("קישור.txt", "קישור.txt")] {
            let s = t.o.fill_template(&t.p("tpl").join(from), &d, &go()).unwrap();
            assert_eq!(name(&s), to);
            let m = at(&s).symlink_metadata().unwrap();
            assert!(m.is_file() && m.mode() & 0o200 != 0 && m.mtime() > 1_000_000_000);
            assert_eq!(fs::read_to_string(at(&s)).unwrap(), "תבנית");
        }
        assert!(t.o.fill_template(&t.p("tpl"), &d, &go()).is_err());
        assert!(matches!(t.o.new_file(Path::new("/etc"), "x", b""), Err(Fault::Protected)));
        assert!(t.o.new_file(Path::new(crate::system::RECENT), "x", b"").is_err());
        assert_eq!(fs::read_dir(&d).unwrap().count(), 5);
    }
    #[test]
    fn a_folder_never_goes_into_itself() {
        let t = T::new();
        let src = sample(&t);
        std::os::unix::fs::symlink(src.join("עמוק"), t.p("way")).unwrap();
        let before = all(&t.w());
        for d in [src.clone(), src.join("עמוק"), t.p("way")] {
            assert!(matches!(t.o.copy(&src, &d, &go()), Err(Fault::Inside)));
            assert!(matches!(t.o.move_to(&src, &d, &mut vec![], &go()), Err(Fault::Inside)));
        }
        assert_eq!(before, all(&t.w()));
    }
    #[test]
    fn stopping_leaves_no_trace() {
        let t = T::new();
        let (src, d) = (sample(&t), t.dir("dst"));
        let stop = AtomicBool::new(false);
        let r = t.o.copy(&src, &d, &Job { stop: &stop, bytes: &|_| stop.store(true, Ordering::Relaxed) });
        assert!(matches!(r, Err(Fault::Stopped)));
        assert!(all(&d).is_empty());
    }
    #[test]
    fn move_and_undo() {
        let t = T::new();
        let src = sample(&t);
        let before = all(&t.p("src"));
        t.put("dst/תיקייה/x", "mine");
        let mut m = vec![];
        t.o.move_to(&src, &t.p("dst"), &mut m, &go()).unwrap();
        let m = m.remove(0);
        assert!(!exists(&src));
        assert_eq!(name(&m), "תיקייה (2)");
        let (redo, bad) = t.o.undo(&[m], &go());
        assert!(bad.is_empty());
        assert_eq!(before, all(&t.p("src")));
        assert_eq!(fs::read_to_string(t.p("dst/תיקייה/x")).unwrap(), "mine");
        t.o.undo(&redo, &go());
        assert!(!exists(&src));
    }
    #[test]
    fn replacing() {
        let t = T::new();
        let new = t.put("a/x.txt", "new");
        let old = t.put("b/x.txt", "old");
        let b = t.p("b");
        let names = |d: &Path| fs::read_dir(d).unwrap().count();
        // a copy: the old one is in the trash, and undo brings it back
        let mut s = vec![];
        t.o.replace(&new, &b, true, false, &mut s, &go()).unwrap();
        assert_eq!((fs::read_to_string(&old).unwrap().as_str(), names(&b), t.notes()), ("new", 1, 1));
        assert!(matches!(&s[..], [Step::Trashed { .. }, Step::Made { .. }]));
        assert!(t.o.undo(&s, &go()).1.is_empty());
        assert_eq!((fs::read_to_string(&old).unwrap().as_str(), names(&b)), ("old", 1));
        // stopped halfway: the old one never moved
        let stop = AtomicBool::new(true);
        let mut s = vec![];
        assert!(matches!(t.o.replace(&new, &b, true, false, &mut s, &Job { stop: &stop, bytes: &|_| {} }), Err(Fault::Stopped)));
        assert_eq!((fs::read_to_string(&old).unwrap().as_str(), names(&b), s.len()), ("old", 1, 0));
        // without a trash
        t.o.replace(&new, &b, true, true, &mut s, &go()).unwrap();
        assert_eq!((fs::read_to_string(&old).unwrap().as_str(), names(&b), s.len()), ("new", 1, 1));
        // a move
        fs::write(&new, "newer").unwrap();
        let mut s = vec![];
        t.o.replace(&new, &b, false, false, &mut s, &go()).unwrap();
        assert!(!new.exists() && fs::read_to_string(&old).unwrap() == "newer" && names(&b) == 1);
        assert!(t.o.undo(&s, &go()).1.is_empty());
        assert_eq!((fs::read_to_string(&old).unwrap().as_str(), fs::read_to_string(&new).unwrap().as_str()), ("new", "newer"));
        // never a folder with what it holds
        t.put("c/c/f", "deep");
        assert!(matches!(t.o.replace(&t.p("c/c"), &t.w(), false, false, &mut s, &go()), Err(Fault::Inside)));
        assert!(t.p("c/c/f").exists());
    }
    #[test]
    fn a_claimed_name_is_never_written_over() {
        let t = T::new();
        let (a, d) = (t.put("a", "mine"), t.dir("d"));
        t.put("d/in", "x");
        let taken = t.put("taken", "theirs");
        t.put("full/f", "theirs");
        for (from, to) in [(&a, "taken"), (&a, "full"), (&d, "full"), (&d, "taken")] {
            assert_eq!(rename_claimed(from, &t.p(to)).unwrap_err().kind(), ErrorKind::AlreadyExists);
        }
        assert_eq!((fs::read_to_string(&taken).unwrap(), fs::read_to_string(t.p("full/f")).unwrap()), ("theirs".into(), "theirs".into()));
        rename_claimed(&d, &t.p("d2")).unwrap();
        rename_claimed(&a, &t.p("a2")).unwrap();
        assert!(t.p("d2/in").exists() && !a.exists() && !d.exists());
        // someone else is after the same name: only one gets it
        for i in 0..300 {
            let (from, to) = (t.put(&format!("f{i}"), "mine"), t.p(&format!("t{i}")));
            let to2 = to.clone();
            let other = std::thread::spawn(move || File::create_new(to2).and_then(|mut f| f.write_all(b"theirs")).is_ok());
            let me = rename_claimed(&from, &to).is_ok();
            assert!(me != other.join().unwrap());
            assert_eq!(fs::read_to_string(&to).unwrap(), if me { "mine" } else { "theirs" });
        }
    }
    #[test]
    fn what_changes_meanwhile_is_not_removed() {
        let t = T::new();
        let d = t.dir("d");
        for n in ["same", "changed", "sub/same", "sub2/same"] {
            t.put(&format!("d/{n}"), "1");
        }
        let was = looks(&d).unwrap();
        t.put("d/changed", "2");
        t.put("d/sub/new", "3");
        assert!(matches!(t.o.leave(&d, &was), Err(Fault::Changed)));
        assert_eq!(all(&d).len(), 3, "{:?}", all(&d));
        assert!(d.join("changed").exists() && d.join("sub/new").exists());
        let was = looks(&d).unwrap();
        t.o.leave(&d, &was).unwrap();
        assert!(!d.exists());
    }
    #[test]
    fn a_file_that_changes_while_it_is_copied() {
        let t = T::new();
        let (a, dst) = (t.put("a", "first"), t.dir("dst"));
        let n = std::cell::Cell::new(0);
        // written to once: copied anew
        let job = Job { stop: &NEVER, bytes: &|_| { if n.replace(n.get() + 1) == 0 { fs::write(&a, "a longer second").unwrap() } } };
        let s = t.o.copy(&a, &dst, &job).unwrap();
        assert_eq!(fs::read_to_string(at(&s)).unwrap(), "a longer second");
        // again and again: said, and nothing is left of the copy
        let job = Job { stop: &NEVER, bytes: &|_| { n.set(n.get() + 1); fs::write(&a, "x".repeat(n.get())).unwrap() } };
        assert!(matches!(t.o.copy(&a, &dst, &job), Err(Fault::Changed)));
        assert_eq!(fs::read_dir(&dst).unwrap().count(), 1);
        // the same while it moves to another drive, after it was copied
        let Ok(far) = tempfile::tempdir_in("/dev/shm") else { return };
        let mut t = T::new();
        if device(far.path()) == device(&t.w()) {
            return;
        }
        t.o.system = &[];
        for late in 1..6 {
            let d = t.dir("m");
            t.put("m/f", "before");
            let n = std::cell::Cell::new(0);
            let job = Job { stop: &NEVER, bytes: &|_| { n.set(n.get() + 1); if n.get() == late { fs::write(d.join("f"), "after!").unwrap() } } };
            let mut s = vec![];
            let r = t.o.move_to(&d, far.path(), &mut s, &job);
            let kept = |p: PathBuf| fs::read_to_string(p).is_ok_and(|x| x == if n.get() >= late { "after!" } else { "before" });
            assert!(kept(d.join("f")) || r.is_ok() && kept(far.path().join("m/f")), "{late}: {r:?}");
            t.o.undo(&s, &go());
            let _ = fs::remove_dir_all(far.path().join("m"));
        }
    }
    #[test]
    fn left_behind_and_put_in_order() {
        let t = T::new();
        // no process has this number
        let old = t.put(".klasor-old-4194999-3.מכתב.v2.txt", "original");
        let part = t.put(".klasor-part-4194999-4/x", "half").parent().unwrap().to_path_buf();
        t.put("מכתב.v2.txt", "new");
        for n in [".klasor-part-x-1", ".klasor-hint", "a.klasor-old-1-1", ".klasor-old-"] {
            assert_eq!(left_behind(&t.put(n, "")), None, "{n}");
        }
        assert_eq!(left_behind(&t.put(&format!(".klasor-old-{}-1.a", std::process::id()), "")), None, "still at work");
        let (a, b) = (left_behind(&old).unwrap(), left_behind(&part).unwrap());
        assert_eq!((a.was.clone().unwrap().to_str().unwrap(), &b.was), ("מכתב.v2.txt", &None));
        let s = t.o.bring_back(&a).unwrap();
        assert_eq!(fs::read_to_string(t.p("מכתב.v2 (2).txt")).unwrap(), "original");
        assert!(matches!(t.o.bring_back(&b).unwrap(), Step::Trashed { .. }) && !part.exists());
        assert!(t.o.undo(&[s], &go()).1.is_empty() && old.exists());
        // the names that are really given can be read back
        let n = aside_name(&t.w(), OsStr::new("a.b"));
        assert!(n.file_name().unwrap().to_str().unwrap().ends_with(".a.b") && passing(n.file_name().unwrap()));
        assert!(aside_name(&t.w(), OsStr::new(&"x".repeat(250))).file_name().unwrap().len() < 255);
    }
    #[test]
    fn names_that_are_not_text() {
        let t = T::new();
        let n = OsStr::from_bytes(b"\xf9\xec\xe5\xed.txt");
        fs::write(t.w().join(n), "1").unwrap();
        let f = free_name(&t.w(), n, false);
        assert_eq!(f.file_name().unwrap().as_bytes(), b"\xf9\xec\xe5\xed (2).txt");
        // two such names stay two in an archive
        let d = t.dir("d");
        for b in [&b"\xe0"[..], b"\xe1"] {
            fs::write(d.join(OsStr::from_bytes(b)), b).unwrap();
        }
        for k in [pack::Kind::Zip, pack::Kind::TarGz] {
            let out = t.dir(&format!("o{}", k.ext()));
            let Step::Made { path } = t.o.pack(&[d.clone()], &out, "a", k, None, &CALM).unwrap() else { panic!() };
            let Step::Made { path } = t.o.unpack(&path, &[], &out, None, &CALM).unwrap().0.remove(0) else { panic!() };
            assert_eq!(fs::read_dir(&path).unwrap().count(), 2, "{}", k.ext());
        }
    }
    #[test]
    fn rights_of_others_go_along() {
        let t = T::new();
        let a = t.put("a", "1");
        // user rw, user 1234 r, group -, mask r, others -
        let mut v = 2u32.to_le_bytes().to_vec();
        for (tag, perm, id) in [(1u16, 6u16, u32::MAX), (2, 4, 1234), (4, 0, u32::MAX), (16, 4, u32::MAX), (32, 0, u32::MAX)] {
            v.extend([&tag.to_le_bytes()[..], &perm.to_le_bytes(), &id.to_le_bytes()].concat());
        }
        let k = c"system.posix_acl_access";
        // SAFETY: valid strings, and buffers of the size that is told.
        if unsafe { libc::setxattr(cstr(&a).unwrap().as_ptr(), k.as_ptr(), v.as_ptr().cast(), v.len(), 0) } != 0 {
            return;
        }
        let s = t.o.copy(&a, &t.dir("dst"), &go()).unwrap();
        let mut b = vec![0u8; 200];
        let n = unsafe { libc::getxattr(cstr(at(&s)).unwrap().as_ptr(), k.as_ptr(), b.as_mut_ptr().cast(), b.len()) };
        assert_eq!(&b[..n.max(0) as usize], &v[..]);
    }
    #[test]
    fn endless_lists_end() {
        let t = T::new();
        let names: Vec<String> = (0..3500).map(|i| format!("{i}")).collect();
        fs::write(t.p("x.tar"), tar(&names.iter().map(|n| (n.as_str(), b'0', "", "")).collect::<Vec<_>>())).unwrap();
        assert!(matches!(pack::list(&t.p("x.tar"), &NEVER), Err(Fault::Huge)));
    }
    #[test]
    fn a_move_that_left_the_original() {
        let t = T::new();
        let no = || Err(io::Error::from(ErrorKind::PermissionDenied).into());
        let fill = |d: &str| { t.put(&format!("{d}/f/1"), "one"); t.put(&format!("{d}/f/2"), "two"); t.p(&format!("{d}/f")) };
        // nothing of it was removed: undo puts the copy away
        let (a, b) = (fill("a"), fill("b"));
        let mut s = vec![];
        assert!(moved(&a, b.clone(), vec![], no(), &mut s).is_err());
        assert!(t.o.undo(&s, &go()).1.is_empty());
        assert!(a.join("1").exists() && a.join("2").exists() && !b.exists());
        // half of it was: undo brings all of it back, beside what is left
        let b = fill("b");
        fs::remove_file(a.join("1")).unwrap();
        let mut s = vec![];
        assert!(moved(&a, b.clone(), vec![], no(), &mut s).is_err());
        assert!(t.o.undo(&s, &go()).1.is_empty());
        assert!(!b.exists() && a.join("2").exists());
        assert_eq!(fs::read_to_string(t.p("a/f (2)/1")).unwrap(), "one");
    }
    #[test]
    fn locked_archives_are_checked() {
        let t = T::new();
        let a = sample(&t);
        t.put("b.txt", "two");
        let files = [a.clone(), t.p("b.txt")];
        let s = t.o.pack(&files, &t.w(), "x.zip", pack::Kind::Zip, Some("סוד"), &go()).unwrap();
        assert!(t.o.holds(at(&s), &files, "סוד", &go()).unwrap());
        assert!(matches!(t.o.holds(at(&s), &files, "no", &go()), Err(Fault::Password)));
        // changed, or added, after it was packed
        t.put("b.txt", "TWO");
        assert!(!t.o.holds(at(&s), &files, "סוד", &go()).unwrap());
        t.put("b.txt", "two");
        fs::write(a.join("new"), "").unwrap();
        assert!(!t.o.holds(at(&s), &files, "סוד", &go()).unwrap());
        // one without a password is not locked
        let s = t.o.pack(&files, &t.w(), "y.zip", pack::Kind::Zip, None, &go()).unwrap();
        assert!(!t.o.holds(at(&s), &files, "סוד", &go()).unwrap());
    }
    #[test]
    fn told_apart() {
        let t = T::new();
        let a = sample(&t);
        let s = t.o.copy(&a, &t.dir("to"), &go()).unwrap();
        let b = at(&s).to_path_buf();
        assert!(alike(&a, &b, &[], &go()).unwrap());
        let then = std::time::SystemTime::now();
        assert!(!touched(&b, then));
        std::thread::sleep(std::time::Duration::from_millis(30));
        // the same length, so sizes alone would not tell
        fs::write(b.join("פרק 1.docx"), "ONE").unwrap();
        assert!(!alike(&a, &b, &[], &go()).unwrap());
        assert!(touched(&b, then));
    }
    #[test]
    fn servers_themselves_are_safe() {
        let t = T::new();
        let s = Path::new("/run/user/1000/gvfs/smb-share:server=nas,share=files");
        assert_eq!(t.o.risk(s), Risk::Never);
        assert_eq!(t.o.risk(&s.join("a")), Risk::Normal);
        assert!(!t.o.has_trash(s));
    }
    #[test]
    fn names_that_windows_takes() {
        for (a, b) in [("ת\"ז.pdf", "ת״ז.pdf"), ("5\" disk", "5” disk"), ("10:30?.txt", "10-30.txt"), ("<a>|b\\c*", "(a)-b-c_"), ("סוף. ", "סוף"), ("???", "_"), ("a\nb", "a_b")] {
            assert!(odd(a) && !odd(b));
            assert_eq!(tame(a), b);
        }
        assert!(!odd("רגיל (2) – ל'.txt"));
    }
    /// A folder that acts like a Windows drive for names, and is one drive
    /// away if there is another.
    #[test]
    fn a_strict_drive() {
        let far = tempfile::tempdir_in("/dev/shm").unwrap_or_else(|_| tempfile::tempdir().unwrap());
        let mut t = T::new();
        t.o.system = &[];
        let far = far.path().canonicalize().unwrap();
        *t.o.strict.lock().unwrap() = Some((far.clone(), true));
        t.put("src/ת\"ז.pdf", "1");
        t.put("src/ת״ז.pdf", "2");
        t.put("src/in: a/b?.txt", "3");
        let src = t.p("src");
        let before = all(&src);
        // a copy
        let s = t.o.copy(&src, &far, &go()).unwrap();
        let got = all(at(&s));
        assert!(got.keys().all(|p| !odd(&p.to_string_lossy())), "{got:?}");
        assert_eq!((got.len(), before.len()), (before.len(), all(&src).len()));
        let (a, b) = (at(&s).join("ת״ז.pdf"), at(&s).join("in- a/b.txt"));
        assert_eq!((fs::read_to_string(a).unwrap(), fs::read_to_string(b).unwrap()), ("2".into(), "3".into()));
        assert_eq!(t.o.fitted.lock().unwrap().len(), 3);
        // a move: undone, every name is as it was, and redone too
        let mut s = vec![];
        t.o.move_to(&src, &far, &mut s, &go()).unwrap();
        assert!(!exists(&src));
        let moved = |s: &[Step]| s.iter().any(|s| matches!(s, Step::Moved { to, .. } if to.starts_with(&far)));
        assert!(moved(&s));
        if device(&far) != device(&t.w()) {
            assert_eq!(s.len(), 4);
        }
        let (redo, bad) = t.o.undo(&s, &go());
        assert!(bad.is_empty(), "{bad:?}");
        assert_eq!(before, all(&src));
        let (s, bad) = t.o.undo(&redo, &go());
        assert!(bad.is_empty() && !exists(&src) && moved(&s), "{bad:?}");
        assert!(t.o.undo(&s, &go()).1.is_empty());
        assert_eq!(before, all(&src));
        // replacing finds the one with the other name
        *t.o.strict.lock().unwrap() = Some((far.clone(), true));
        let one = t.put("ד\"ש", "new");
        fs::write(far.join("ד״ש"), "old").unwrap();
        assert_eq!(t.o.landing(&one, &far), Some(far.join("ד״ש")));
        t.o.replace(&one, &far, true, true, &mut vec![], &go()).unwrap();
        assert_eq!(fs::read_to_string(far.join("ד״ש")).unwrap(), "new");
        // here, any name is fine
        assert!(!is_strict(&t.w()));
        assert_eq!(name(&t.o.copy(&one, &t.dir("x"), &go()).unwrap()), "ד\"ש");
    }
    #[test]
    fn putting_away_what_was_merged() {
        let t = T::new();
        let same = t.put("from/x/same", "1");
        fs::create_dir_all(t.p("from/x/empty/deep")).unwrap();
        let (p, mut s) = (t.p("from/x"), vec![]);
        // a file that nobody spoke of stays, with its folder
        let other = t.put("from/x/other", "2");
        let left = std::collections::HashSet::from([same.clone()]);
        t.o.put_away(&p, &left, &mut s).unwrap();
        assert!(s.is_empty() && exists(&other));
        fs::remove_file(other).unwrap();
        t.o.put_away(&p, &left, &mut s).unwrap();
        assert!(s.len() == 1 && !exists(&p));
        assert!(t.o.undo(&s, &go()).1.is_empty());
        assert!(exists(&same) && exists(&t.p("from/x/empty/deep")));
    }
    #[test]
    fn move_between_drives() {
        // /dev/shm is usually another file system than the temporary folder
        let Ok(far) = tempfile::tempdir_in("/dev/shm") else { return };
        let mut t = T::new();
        if device(far.path()) == device(&t.w()) {
            return;
        }
        assert_eq!(t.o.risk(&far.path().join("x")), Risk::Never);
        // stands in for a USB drive: only the "/dev" rule is lifted
        t.o.system = &[];
        let src = sample(&t);
        let before = all(&src);
        let mut m = vec![];
        t.o.move_to(&src, far.path(), &mut m, &go()).unwrap();
        let m = m.remove(0);
        assert!(!exists(&src));
        assert_eq!(before, all(at(&m)));
        assert!(t.o.undo(&[m], &go()).1.is_empty());
        assert_eq!(before, all(&src));
        assert!(all(far.path()).is_empty());
        // something that cannot be copied keeps the original whole
        let pipe = cstr(&src.join("pipe")).unwrap();
        // SAFETY: a valid path inside this test's folder.
        assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
        assert!(matches!(t.o.move_to(&src, far.path(), &mut vec![], &go()), Err(Fault::Special)));
        fs::remove_file(src.join("pipe")).unwrap();
        assert_eq!(before, all(&src));
        assert!(all(far.path()).is_empty());
    }
    #[test]
    fn trash_restore_and_undo() {
        let t = T::new();
        let src = sample(&t);
        let before = all(&src);
        let s = t.o.trash(&src).unwrap();
        assert!(!exists(&src) && t.o.is_trash(at(&s).parent().unwrap()));
        assert_eq!(t.o.origin(at(&s)).unwrap().0, src);
        // a second one of the same name lives beside it
        sample(&t);
        let s2 = t.o.trash(&src).unwrap();
        assert_ne!(at(&s), at(&s2));
        assert_eq!(t.notes(), 2);
        let (redo, bad) = t.o.undo(&[s2], &go());
        assert!(bad.is_empty());
        assert_eq!(before.len(), all(&src).len());
        // the place is taken: comes back beside it, nothing lost
        assert_eq!(name(&t.o.restore(at(&s), &go()).unwrap()), "תיקייה (2)");
        assert_eq!(t.notes(), 0);
        // and undoing the undo trashes it again
        t.o.undo(&redo, &go());
        assert!(!exists(&src));
        // its folder is gone meanwhile: made again
        fs::remove_dir_all(t.p("src")).unwrap();
        let f = fs::read_dir(t.o.trash.join("files")).unwrap().next().unwrap().unwrap().path();
        t.o.restore(&f, &go()).unwrap();
        assert!(exists(&src));
    }
    #[test]
    fn what_cannot_go_back_is_told() {
        let t = T::new();
        let e = || Fault::NoSpace;
        // a became x, and then something else took the name
        let steps = [Step::Moved { from: t.p("a"), to: t.put("x", "mine") }];
        t.put("a", "other");
        let Fault::Astray(why, v) = t.o.give_back(&steps, e()) else { panic!() };
        assert!(matches!(*why, Fault::NoSpace));
        assert_eq!(v, [t.p("a (2)")]);
        assert_eq!((fs::read_to_string(t.p("a")).unwrap(), fs::read_to_string(&v[0]).unwrap()), ("other".into(), "mine".into()));
        // its folder is gone, and a file has that name
        let steps = [Step::Moved { from: t.p("a/b"), to: t.put("y", "mine") }];
        assert!(matches!(t.o.give_back(&steps, e()), Fault::Astray(_, v) if v == [t.p("y")]));
        // all in order: nothing to tell
        let steps = [Step::Moved { from: t.p("z"), to: t.p("y") }];
        assert!(matches!(t.o.give_back(&steps, e()), Fault::NoSpace));
        // the one that a "replace for good" had put aside
        let old = t.put(".klasor-old-1-1.z", "old");
        assert!(matches!(step_back(&old, &t.p("z"), e()), Fault::Astray(_, v) if v == [t.p("z (2)")]));
        assert!(matches!(step_back(&t.p("z (2)"), &t.p("q"), e()), Fault::NoSpace));
        assert_eq!(fs::read_to_string(t.p("q")).unwrap(), "old");
    }
    #[test]
    fn undo_of_a_copy_keeps_later_work() {
        let t = T::new();
        let c = t.o.copy(&t.put("a.txt", "x"), &t.dir("d"), &go()).unwrap();
        fs::write(at(&c), "edited since").unwrap();
        let (redo, _) = t.o.undo(std::slice::from_ref(&c), &go());
        assert!(!exists(at(&c)));
        t.o.undo(&redo, &go());
        assert_eq!(fs::read_to_string(at(&c)).unwrap(), "edited since");
    }
    #[test]
    fn rename_and_new_folder() {
        let t = T::new();
        let a = t.put("a.txt", "a");
        t.put("b.txt", "b");
        assert!(matches!(t.o.rename(&a, "b.txt"), Err(Fault::Io(e)) if e.kind() == ErrorKind::AlreadyExists));
        for n in ["", ".", "..", "x/y", &"x".repeat(256)] {
            assert!(t.o.rename(&a, n).is_err(), "{n}");
        }
        let s = t.o.rename(&a, "פתקים – חדש.txt").unwrap();
        assert_eq!(fs::read_to_string(at(&s)).unwrap(), "a");
        t.o.undo(&[s], &go());
        assert!(exists(&a));
        let n = t.o.new_folder(&t.w(), "New folder").unwrap();
        let m = t.o.new_folder(&t.w(), "New folder").unwrap();
        assert_eq!(name(&m), "New folder (2)");
        assert!(t.o.undo(&[n, m], &go()).1.is_empty());
    }
    #[test]
    fn deleting_a_link_keeps_its_target() {
        let t = T::new();
        let f = t.put("real/keep.txt", "k");
        std::os::unix::fs::symlink(t.p("real"), t.p("link")).unwrap();
        t.o.delete(&t.p("link")).unwrap();
        assert!(exists(&f) && !exists(&t.p("link")));
        let s = t.o.trash(&f).unwrap();
        t.o.delete(at(&s)).unwrap();
        assert_eq!(t.notes(), 0);
    }
    #[test]
    fn free_names() {
        let t = T::new();
        t.put("a (2).txt", "");
        assert_eq!(free_name(&t.w(), OsStr::new("a (2).txt"), false), t.p("a (3).txt"));
        let long = format!("{}.txt", "ש".repeat(125));
        t.put(&long, "");
        let n = free_name(&t.w(), OsStr::new(&long), false);
        assert!(n.file_name().unwrap().len() <= 255 && n.to_str().unwrap().ends_with(" (2).txt"));
        assert_eq!(decode(&encode(Path::new("/א %41/b"))), Path::new("/א %41/b"));
    }

    static NEVER: AtomicBool = AtomicBool::new(false);
    const CALM: Job = Job { stop: &NEVER, bytes: &|_| {} };
    #[test]
    fn packing_and_unpacking() {
        let t = T::new();
        t.put("src/מכתב.txt", "שלום");
        t.put("src/sub/run.sh", "#!/bin/sh");
        fs::set_permissions(t.p("src/sub/run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
        t.dir("src/empty");
        std::os::unix::fs::symlink("מכתב.txt", t.p("src/link")).unwrap();
        fs::write(t.p("src/big"), vec![7u8; 3 << 20]).unwrap();
        t.put("other.txt", "o");
        for k in pack::Kind::ALL {
            let out = t.dir(&format!("out-{}", k.ext()));
            let name = format!("a.{}", k.ext());
            let files = [t.p("src"), t.p("other.txt")];
            let Step::Made { path } = t.o.pack(&files, &out, &name, k, None, &CALM).unwrap() else { panic!() };
            assert_eq!(path, out.join(&name));
            // a second one does not replace the first
            let Step::Made { path: two } = t.o.pack(&files, &out, &name, k, None, &CALM).unwrap() else { panic!() };
            assert_eq!(two, out.join(format!("a (2).{}", k.ext())));
            let (s, bad) = t.o.unpack(&path, &[], &out, None, &CALM).unwrap();
            assert_eq!((s, bad.len()), (vec![Step::Made { path: out.join("a") }], 0));
            let (mut x, mut y) = (all(&out.join("a/src")), all(&t.p("src")));
            // folder and link times are not kept by every kind
            let strip = |m: &mut BTreeMap<PathBuf, String>| m.values_mut().for_each(|v| *v = v.split(" @").next().unwrap().to_string());
            strip(&mut x);
            strip(&mut y);
            assert_eq!(x, y, "{}", k.ext());
            assert_eq!(fs::read_to_string(out.join("a/other.txt")).unwrap(), "o");
            // one item from the middle, without the folders around it
            let one = t.dir(&format!("one-{}", k.ext()));
            let (s, _) = t.o.unpack(&path, &["src/sub".into()], &one, None, &CALM).unwrap();
            assert_eq!(s, vec![Step::Made { path: one.join("sub") }]);
            assert_eq!(fs::read_dir(&one).unwrap().count(), 1);
            assert_eq!(fs::read_to_string(one.join("sub/run.sh")).unwrap(), "#!/bin/sh");
        }
    }
    #[test]
    fn one_thing_needs_no_folder() {
        let t = T::new();
        let f = t.put("a.txt", "x");
        let z = t.o.pack(&[f.clone()], &t.w(), "z.zip", pack::Kind::Zip, None, &CALM).unwrap();
        let Step::Made { path } = z else { panic!() };
        let (s, _) = t.o.unpack(&path, &[], &t.w(), None, &CALM).unwrap();
        // beside the original, not over it
        assert_eq!(s, vec![Step::Made { path: t.p("a (2).txt") }]);
        assert_eq!(fs::read_dir(t.w()).unwrap().count(), 3);
    }
    #[test]
    fn passwords() {
        let t = T::new();
        let f = t.put("a.txt", "secret");
        let Step::Made { path } = t.o.pack(&[f], &t.w(), "z.zip", pack::Kind::Zip, Some("סוד1"), &CALM).unwrap() else { panic!() };
        assert!(!fs::read(&path).unwrap().windows(6).any(|w| w == b"secret"));
        let l = pack::list(&path, &AtomicBool::new(false)).unwrap();
        assert!(l[0].locked);
        let out = t.dir("out");
        assert!(matches!(t.o.unpack(&path, &[], &out, None, &CALM), Err(Fault::Password)));
        assert!(matches!(t.o.unpack(&path, &[], &out, Some("no"), &CALM), Err(Fault::Password)));
        assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
        t.o.unpack(&path, &[], &out, Some("סוד1"), &CALM).unwrap();
        assert_eq!(fs::read_to_string(out.join("a.txt")).unwrap(), "secret");
    }
    /// A tar file by hand, with whatever names an attacker likes.
    fn tar(items: &[(&str, u8, &str, &str)]) -> Vec<u8> {
        let mut o = vec![];
        for (name, kind, link, body) in items {
            let mut h = [0u8; 512];
            h[..name.len()].copy_from_slice(name.as_bytes());
            h[100..107].copy_from_slice(b"0000644");
            h[108..115].copy_from_slice(b"0000000");
            h[116..123].copy_from_slice(b"0000000");
            h[124..135].copy_from_slice(format!("{:011o}", body.len()).as_bytes());
            h[136..147].copy_from_slice(b"00000000000");
            h[148..156].copy_from_slice(b"        ");
            h[156] = *kind;
            h[157..157 + link.len()].copy_from_slice(link.as_bytes());
            h[257..265].copy_from_slice(b"ustar\x0000");
            let sum: u32 = h.iter().map(|b| *b as u32).sum();
            h[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
            o.extend(h);
            o.extend(body.as_bytes());
            o.resize(o.len().div_ceil(512) * 512, 0);
        }
        o.resize(o.len() + 1024, 0);
        o
    }
    #[test]
    fn hostile_archives_stay_inside() {
        let t = T::new();
        let safe = t.put("safe.txt", "untouched");
        let victim = t.dir("victim");
        let f = t.p("x.tar");
        fs::write(&f, tar(&[
            ("../safe.txt", b'0', "", "gotcha"),
            ("/abs.txt", b'0', "", "abs"),
            // a link to a folder outside, then a file "in" it
            ("door", b'2', victim.to_str().unwrap(), ""),
            ("door/in.txt", b'0', "", "gotcha"),
            ("ok.txt", b'0', "", "ok"),
        ])).unwrap();
        let out = t.dir("out");
        let (s, bad) = t.o.unpack(&f, &[], &out, None, &CALM).unwrap();
        assert_eq!((s, bad), (vec![Step::Made { path: out.join("x") }], vec!["../safe.txt".to_string()]));
        assert_eq!(fs::read_to_string(safe).unwrap(), "untouched");
        assert_eq!(fs::read_dir(&victim).unwrap().count(), 0);
        assert_eq!(fs::read_to_string(out.join("x/ok.txt")).unwrap(), "ok");
        assert_eq!(fs::read_to_string(out.join("x/abs.txt")).unwrap(), "abs");
        assert!(out.join("x/door").symlink_metadata().unwrap().is_dir());
    }
    #[test]
    fn archives_with_a_name_for_two() {
        let mut t = T::new();
        let f = t.p("x.tar");
        fs::write(&f, tar(&[
            ("d/in.txt", b'0', "", "in"),
            ("d", b'0', "", "a file with the name of a folder"),
            ("f", b'0', "", "file"),
            ("f/", b'5', "", ""),
            ("f/under.txt", b'0', "", "no"),
            ("twice", b'0', "", "1"),
            ("twice", b'0', "", "2"),
            ("a:b", b'0', "", "colon"),
            ("a-b", b'0', "", "dash"),
        ])).unwrap();
        let out = t.dir("out");
        let (_, bad) = t.o.unpack(&f, &[], &out, None, &CALM).unwrap();
        let read = |n: &str| fs::read_to_string(out.join("x").join(n)).unwrap();
        assert_eq!(bad, ["d", "f", "f/under.txt"]);
        assert_eq!(["d/in.txt", "f", "twice", "a:b", "a-b"].map(read), ["in", "file", "2", "colon", "dash"]);
        // a drive on which two of the names become one
        let out = t.dir("strict");
        t.o.system = &[];
        *t.o.strict.lock().unwrap() = Some((out.clone(), true));
        t.o.unpack(&f, &[], &out, None, &CALM).unwrap();
        let v: std::collections::BTreeSet<String> = fs::read_dir(out.join("x")).unwrap().flatten().filter(|e| e.path().is_file()).map(|e| fs::read_to_string(e.path()).unwrap()).collect();
        assert!(v.contains("colon") && v.contains("dash"), "{v:?}");
    }
    #[test]
    fn broken_and_stopped_leave_nothing() {
        let t = T::new();
        fs::write(t.p("big"), (0..2_000_000u32).flat_map(|i| i.wrapping_mul(2654435761).to_le_bytes()).collect::<Vec<u8>>()).unwrap();
        let Step::Made { path } = t.o.pack(&[t.p("big")], &t.w(), "z.zip", pack::Kind::Zip, None, &CALM).unwrap() else { panic!() };
        let out = t.dir("out");
        let stop = AtomicBool::new(false);
        let job = Job { stop: &stop, bytes: &|n| if n > 0 { stop.store(true, Ordering::Relaxed) } };
        assert!(matches!(t.o.unpack(&path, &[], &out, None, &job), Err(Fault::Stopped)));
        assert!(matches!(t.o.pack(&[t.p("big")], &out, "b.7z", pack::Kind::SevenZ, None, &job), Err(Fault::Stopped)));
        fs::write(t.p("bad.zip"), b"not an archive at all").unwrap();
        assert!(matches!(t.o.unpack(&t.p("bad.zip"), &[], &out, None, &CALM), Err(Fault::Archive(_))));
        let mut half = fs::read(&path).unwrap();
        half.truncate(half.len() / 2);
        fs::write(t.p("half.zip"), half).unwrap();
        assert!(t.o.unpack(&t.p("half.zip"), &[], &out, None, &CALM).is_err());
        assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
    }
    #[test]
    fn renames_many_or_none() {
        let t = T::new();
        let w = t.w();
        let put = |n: &str| fs::write(w.join(n), n).unwrap();
        ["a", "b", "c", "1", "2", "3", "x"].iter().for_each(|n| put(n));
        fs::create_dir(w.join("d")).unwrap();
        put("d/in");
        let read = |n: &str| fs::read_to_string(w.join(n)).unwrap();
        let v = |p: &[(&str, &str)]| p.iter().map(|(a, b)| (w.join(a), b.to_string())).collect::<Vec<_>>();
        let before = all(&w);
        let stop = AtomicBool::new(false);
        let job = Job { stop: &stop, bytes: &|_| {} };
        // a circle, a chain, and a folder with something inside it
        let s = t.o.rename_all(&v(&[("a", "b"), ("b", "c"), ("c", "a"), ("1", "2"), ("2", "3"), ("3", "4"), ("d", "e"), ("d/in", "out"), ("x", "x")]), &job).unwrap();
        assert_eq!(["a", "b", "c", "2", "3", "4", "x", "e/out"].map(read), ["c", "a", "b", "1", "2", "3", "x", "d/in"]);
        let after = all(&w);
        let (redo, bad) = t.o.undo(&s, &job);
        assert!(bad.is_empty());
        assert_eq!(all(&w), before);
        assert!(t.o.undo(&redo, &job).1.is_empty());
        assert_eq!(all(&w), after);
        t.o.undo(&s, &job);
        // one name in use, twice the same, or not allowed: nothing moves
        for p in [&[("a", "q"), ("b", "x")][..], &[("a", "q"), ("b", "q")], &[("a", "q"), ("b", "q/r")], &[("a", "x"), ("x", "x")], &[("a", "q"), ("gone", "w")]] {
            assert!(t.o.rename_all(&v(p), &job).is_err());
            assert_eq!(all(&w), before);
        }
        stop.store(true, Ordering::Relaxed);
        assert!(t.o.rename_all(&v(&[("a", "q")]), &job).is_err());
        assert_eq!(all(&w), before);
    }
}
