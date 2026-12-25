//! Vaults: folders whose files are encrypted, and look like any other folder
//! once the password was given. All of the encryption is gocryptfs's; Klasor
//! starts it, shows what it opened and closes it again. The password goes to
//! it directly and is kept nowhere.

use crate::config;
use crate::i18n::{tr, trn};
use crate::ops::{Ops, Step};
use crate::ui::*;
use crate::window::Win;
use crate::{format, system, work};
use gtk::prelude::*;
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::ffi::OsStr;
use std::io::Write;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::OnceLock;

const TOOL: &str = "gocryptfs";
/// In every vault; says how its password opens it.
const MARK: &str = "gocryptfs.conf";

/// Open vaults show up in here: a folder that only this user can read, and
/// that is gone when the computer is turned off.
pub fn root() -> &'static Path {
    static R: OnceLock<PathBuf> = OnceLock::new();
    R.get_or_init(|| glib::user_runtime_dir().join("klasor"))
}
/// The folder of a vault, as it lies on the disk.
pub fn is(p: &Path) -> bool {
    !system::is_far(p) && !p.starts_with(root()) && p.join(MARK).is_file()
}
/// Something in an open vault. Its name must not be written down elsewhere.
pub fn inside(p: &Path) -> bool {
    p.starts_with(root()) && p != root()
}
/// The open vault itself, seen as a folder.
pub fn is_top(p: &Path) -> bool {
    p.parent() == Some(root())
}
/// A place in a vault that was locked in the meantime. What is written there
/// would be neither encrypted nor kept.
pub fn astray(p: &Path) -> bool {
    inside(p) && !open().iter().any(|o| p.starts_with(&o.at))
}

/// An open vault: its folder on the disk, and where its files are seen.
#[derive(Clone, PartialEq, Debug)]
pub struct Open {
    pub src: PathBuf,
    pub at: PathBuf,
}
pub fn open() -> Vec<Open> {
    std::fs::read("/proc/self/mountinfo").map(|b| parse(&b)).unwrap_or_default()
}
fn parse(b: &[u8]) -> Vec<Open> {
    b.split(|c| *c == b'\n').filter_map(|l| {
        let f: Vec<&[u8]> = l.split(|c| *c == b' ').collect();
        let k = f.iter().position(|x| *x == b"-")?;
        if *f.get(k + 1)? != b"fuse.gocryptfs" {
            return None;
        }
        let path = |b: Vec<u8>| PathBuf::from(std::ffi::OsString::from_vec(b));
        Some(Open { src: path(plain(&octal(f.get(k + 2)?), b'%', 2, 16)), at: path(octal(f.get(4)?)) })
    }).collect()
}
/// "\040" for a space, as the kernel writes it.
fn octal(b: &[u8]) -> Vec<u8> {
    plain(b, b'\\', 3, 8)
}
fn plain(b: &[u8], mark: u8, len: usize, base: u32) -> Vec<u8> {
    let (mut v, mut i) = (vec![], 0);
    while i < b.len() {
        let n = (b[i] == mark).then(|| b.get(i + 1..i + 1 + len)).flatten().and_then(|d| u8::from_str_radix(std::str::from_utf8(d).ok()?, base).ok());
        v.push(n.unwrap_or(b[i]));
        i += if n.is_some() { len + 1 } else { 1 };
    }
    v
}
/// The path in letters that survive the way through the list of mounts.
fn tame(p: &Path) -> String {
    p.as_os_str().as_bytes().iter().map(|b| if b.is_ascii_alphanumeric() || b"/._-".contains(b) { (*b as char).to_string() } else { format!("%{b:02X}") }).collect()
}
fn real(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or(p.into())
}
/// Where the vault `src` is open.
pub fn at(src: &Path) -> Option<PathBuf> {
    let o = open();
    if o.is_empty() {
        return None;
    }
    let src = real(src);
    o.into_iter().find(|o| o.src == src).map(|o| o.at)
}
/// The vault that is seen at `at`.
pub fn behind(at: &Path) -> Option<PathBuf> {
    if !is_top(at) { return None }
    open().into_iter().find(|o| o.at == at).map(|o| o.src)
}
/// Open vaults that lie in one of these folders, or are one.
pub fn under(p: &[PathBuf]) -> Vec<Open> {
    let o = open();
    if o.is_empty() {
        return o;
    }
    let p: Vec<PathBuf> = p.iter().map(|p| real(p)).collect();
    o.into_iter().filter(|o| p.iter().any(|p| o.src.starts_with(p))).collect()
}

/// The vaults of the sidebar: those opened here once and still there, and
/// whichever is open now.
pub fn all() -> Vec<(PathBuf, Option<PathBuf>)> {
    let open = open();
    let mut v: Vec<(PathBuf, Option<PathBuf>)> = config::get(|c| c.vaults.clone()).into_iter().filter(|p| is(p)).map(|p| (p, None)).collect();
    for o in open {
        match v.iter_mut().find(|x| x.0 == o.src) {
            Some(x) => x.1 = Some(o.at),
            None => v.push((o.src, Some(o.at))),
        }
    }
    v
}
/// A vault that would go along with these files.
pub fn among(p: &[PathBuf]) -> Option<PathBuf> {
    p.iter().find(|p| is(p)).cloned().or_else(|| config::get(|c| c.vaults.iter().find(|v| p.iter().any(|p| v.starts_with(p)) && is(v)).cloned()))
}
/// The list goes along with vaults that were moved or renamed.
pub fn follow(steps: &[Step]) {
    let new = |p: &Path| steps.iter().find_map(|s| match s {
        Step::Moved { from, to } => p.strip_prefix(from).ok().map(|r| if r.as_os_str().is_empty() { to.clone() } else { to.join(r) }),
        _ => None,
    });
    if config::get(|c| c.vaults.iter().any(|p| new(p).is_some())) {
        config::set(|c| c.vaults.iter_mut().for_each(|p| if let Some(n) = new(p) { *p = n }));
    }
}

enum Fail {
    Password,
    Says(String),
}
/// Runs gocryptfs with `lines` for its questions.
fn call(args: &[&OsStr], lines: &[&str]) -> Result<(), Fail> {
    let says = |e: std::io::Error| Fail::Says(e.to_string());
    let mut c = Command::new(TOOL).arg("-q").args(args).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(says)?;
    let mut text = lines.join("\n");
    text.push('\n');
    // it may end before it has read them all, and says why
    let _ = c.stdin.take().unwrap().write_all(text.as_bytes());
    let o = c.wait_with_output().map_err(says)?;
    match o.status.code() {
        Some(0) => Ok(()),
        Some(12) => Err(Fail::Password),
        _ => Err(Fail::Says(String::from_utf8_lossy(&o.stderr).lines().filter(|l| !l.trim().is_empty() && !l.contains("syslog")).last().unwrap_or("gocryptfs").trim().into())),
    }
}
fn begin(src: &Path, pw: &str, idle: &str) -> Result<PathBuf, Fail> {
    let says = |e: crate::ops::Fault| Fail::Says(work::why(&e));
    let o = Ops::user();
    let at = o.mount_point(root(), src.file_name().unwrap_or(OsStr::new("vault"))).map_err(says)?;
    let name = tame(src);
    call(&["-idle", idle, "-fsname", &name, "--"].map(OsStr::new).into_iter().chain([src.as_os_str(), at.as_os_str()]).collect::<Vec<_>>(), &[pw]).inspect_err(|_| o.drop_mount_point(&at))?;
    Ok(at)
}

/// Is what does the encryption here? If not, offers to install it.
fn ready(w: &Rc<Win>) -> bool {
    if glib::find_program_in_path(TOOL).is_some() {
        return true;
    }
    let d = Dialog::ask(&w.window, tr("vl_missing"), tr("vl_missing_note"));
    let cmd = "sudo apt install gocryptfs";
    let l = css(label(&format::ltr(cmd)), "field");
    l.set_selectable(true);
    d.body.append(&l);
    if glib::find_program_in_path("apt").is_some() && !system::terminals().is_empty() {
        let w = w.clone();
        d.go(tr("vl_install"), move || {
            let text = format!("{cmd}; echo; read -r _");
            if !system::terminal_run(&glib::home_dir(), &config::get(|c| c.terminal.clone()), OsStr::new(&text)) {
                w.toast(tr("no_terminal"));
            }
        });
    }
    d.cancel();
    d.window.present();
    false
}

fn head(b: &gtk::Box, t: &str) {
    let l = css(label(tr(t)), "bold");
    l.set_margin_top(6);
    b.append(&l);
}
fn password(b: &gtk::Box, t: &str) -> gtk::PasswordEntry {
    head(b, t);
    let e = gtk::PasswordEntry::new();
    e.set_show_peek_icon(true);
    e.set_activates_default(true);
    describe(&e, tr(t));
    b.append(&e);
    e
}
fn small(b: &gtk::Box, t: &str) {
    let l = css(wrap_label(tr(t)), "dim small");
    l.set_width_chars(40);
    b.append(&l);
}
type Work = Box<dyn FnOnce() -> Result<PathBuf, Fail> + Send>;
/// A dialog that stays until its work is done, and tells what went wrong.
/// `make` looks at the fields: what to do, or what is missing.
fn form(d: &Dialog, text: &str, wrong: gtk::PasswordEntry, make: impl Fn() -> Result<Work, &'static str> + 'static, done: impl Fn(PathBuf) + 'static) {
    let bad = css(wrap_label(""), "warn");
    bad.set_width_chars(40);
    bad.set_visible(false);
    d.body.append(&bad);
    let wait = gtk::Spinner::new();
    wait.bind_property("spinning", &wait, "visible").sync_create().build();
    d.buttons.append(&wait);
    let go = css(button("", Some(text), "", || {}), "go");
    let (dw, done) = (d.window.clone(), Rc::new(done));
    let closed = Rc::new(Cell::new(false));
    let c = closed.clone();
    d.window.connect_close_request(move |_| {
        c.set(true);
        glib::Propagation::Proceed
    });
    go.connect_clicked(move |go| {
        let say = {
            let bad = bad.clone();
            move |t: &str| {
                bad.set_text(t);
                bad.set_visible(true);
            }
        };
        let f = match make() {
            Ok(f) => f,
            Err(k) => return say(tr(k)),
        };
        bad.set_visible(false);
        wait.start();
        go.set_sensitive(false);
        let (go, wait, dw, done, wrong, closed) = (go.clone(), wait.clone(), dw.clone(), done.clone(), wrong.clone(), closed.clone());
        glib::spawn_future_local(async move {
            let r = gio::spawn_blocking(f).await.unwrap_or(Err(Fail::Says(String::new())));
            wait.stop();
            go.set_sensitive(true);
            match r {
                Ok(p) => {
                    if !closed.get() {
                        dw.close();
                    }
                    done(p)
                }
                Err(Fail::Password) => {
                    say(tr("vl_wrong"));
                    wrong.grab_focus();
                    wrong.select_region(0, -1);
                }
                Err(Fail::Says(s)) => say(&format!("{} {}", tr("vl_failed"), format::isolate(&s))),
            }
        });
    });
    d.buttons.append(&go);
    d.window.set_default_widget(Some(&go));
    d.cancel();
}
/// Both the same, and not empty.
fn agreed(a: &gtk::PasswordEntry, b: &gtk::PasswordEntry) -> Result<String, &'static str> {
    let (a, b) = (a.text().to_string(), b.text().to_string());
    if a.is_empty() { Err("vl_empty") } else if a != b { Err("vl_differ") } else { Ok(a) }
}

fn keep(src: &Path) {
    if config::get(|c| !c.vaults.iter().any(|p| p == src)) {
        config::set(|c| c.vaults.push(src.into()));
    }
}
/// Asks for the password of a vault, unless it is open, and goes on with the
/// folder that shows its files.
pub fn enter(w: &Rc<Win>, src: &Path, then: impl Fn(&Rc<Win>, &Path) + 'static) {
    if let Some(a) = at(src) {
        return then(w, &a);
    }
    if !is(src) {
        return w.toast(tr("vl_gone"));
    }
    if !ready(w) {
        return;
    }
    let src = real(src);
    let d = Dialog::ask(&w.window, &trn("vl_enter", format::isolate(&name(&src))), tr("vl_enter_note"));
    let e = password(&d.body, "password");
    let (e2, s, w) = (e.clone(), src.clone(), w.clone());
    form(&d, tr("vl_open"), e.clone(), move || {
        let (pw, s, idle) = (e2.text().to_string(), s.clone(), config::get(|c| c.vault_idle.clone()));
        if pw.is_empty() { Err("vl_empty") } else { Ok(Box::new(move || begin(&s, &pw, &idle))) }
    }, move |a| {
        keep(&src);
        w.side_changed();
        then(&w, &a)
    });
    d.window.present();
    e.grab_focus();
}
pub fn name(src: &Path) -> String {
    src.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned())
}
/// "New vault" in the folder that is open.
pub fn create(w: &Rc<Win>) {
    if !ready(w) {
        return;
    }
    let dir = w.dir();
    let d = Dialog::ask(&w.window, tr("vl_new").trim_end_matches('…'), tr("vl_new_note"));
    head(&d.body, "name");
    let n = gtk::Entry::new();
    n.set_text(tr("vl_name"));
    n.set_activates_default(true);
    describe(&n, tr("name"));
    d.body.append(&field(&n));
    let (a, b) = (password(&d.body, "password"), password(&d.body, "vl_again"));
    small(&d.body, "vl_forgot");
    let made: Rc<RefCell<PathBuf>> = Rc::default();
    let (n2, m, w) = (n.clone(), made.clone(), w.clone());
    form(&d, tr("vl_create"), a.clone(), move || {
        let name = n2.text().trim().to_string();
        if !crate::ops::valid_name(&name) {
            return Err("bad_name");
        }
        let (pw, dir, idle) = (agreed(&a, &b)?, dir.clone(), config::get(|c| c.vault_idle.clone()));
        // told in advance, since only the open vault comes back
        m.replace(dir.join(&name));
        if crate::ops::exists(&dir.join(&name)) {
            return Err("vl_taken");
        }
        Ok(Box::new(move || {
            let o = Ops::user();
            let step = o.new_folder(&dir, &name).map_err(|e| Fail::Says(work::why(&e)))?;
            let Step::Made { path } = &step else { unreachable!() };
            call(&[OsStr::new("-init"), OsStr::new("--"), path.as_os_str()], &[&pw]).inspect_err(|_| o.drop_mount_point(path))?;
            begin(&real(path), &pw, &idle)
        }))
    }, move |at| {
        let src = real(&made.borrow());
        keep(&src);
        w.side_changed();
        w.go(&at);
        w.toast(&trn("vl_made", format::isolate(&name(&src))));
    });
    d.window.present();
    n.grab_focus();
}
pub fn change(w: &Rc<Win>, src: &Path) {
    if !ready(w) {
        return;
    }
    let d = Dialog::ask(&w.window, &trn("vl_change_of", format::isolate(&name(src))), tr("vl_change_note"));
    let old = password(&d.body, "vl_old");
    let (a, b) = (password(&d.body, "vl_fresh"), password(&d.body, "vl_again"));
    small(&d.body, "vl_forgot");
    let (o, s, w) = (old.clone(), src.to_path_buf(), w.clone());
    form(&d, tr("save"), old.clone(), move || {
        let (was, now, s) = (o.text().to_string(), agreed(&a, &b)?, s.clone());
        Ok(Box::new(move || call(&[OsStr::new("-passwd"), OsStr::new("--"), s.as_os_str()], &[&was, &now]).map(|_| s)))
    }, move |_| w.toast(tr("vl_changed")));
    d.window.present();
    old.grab_focus();
}

/// Closes a vault, and then goes on. Whoever shows it leaves it first.
pub fn lock(w: &Rc<Win>, at: &Path, then: impl Fn(&Rc<Win>) + 'static) {
    if work::busy() {
        return w.toast(tr("busy"));
    }
    let Some(v) = open().into_iter().find(|o| o.at == at) else { return then(w) };
    w.leave_to(at, &around(&v.src));
    let (w, at) = (w.clone(), at.to_path_buf());
    glib::spawn_future_local(async move {
        let a = at.clone();
        // what was just being read may need a moment to end
        let r = gio::spawn_blocking(move || {
            for n in 0..6 {
                if n > 0 {
                    std::thread::sleep(std::time::Duration::from_millis(250));
                }
                let end = |x: &str| Command::new(x).arg("-u").arg("--").arg(&a).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
                if end("fusermount3") || end("fusermount") {
                    return Ok(());
                }
            }
            Err(users(&a))
        }).await.unwrap_or(Err(vec![]));
        match r {
            Ok(()) => {
                gone(&w, &v);
                then(&w)
            }
            Err(who) => {
                let why = if who.is_empty() { tr("vl_used").into() } else { trn("vl_used_by", who.join(", ")) };
                let d = Dialog::ask(&w.window, &trn("vl_busy", format::isolate(&name(&v.src))), &why);
                d.go(tr("close"), || {});
                d.window.present();
            }
        }
    });
}
/// The programs that have something in there open.
fn users(at: &Path) -> Vec<String> {
    let mut v = vec![];
    for p in std::fs::read_dir("/proc").into_iter().flatten().flatten().map(|e| e.path()) {
        let on = |l: PathBuf| std::fs::read_link(l).is_ok_and(|t| t.starts_with(at));
        if on(p.join("cwd")) || std::fs::read_dir(p.join("fd")).into_iter().flatten().flatten().any(|f| on(f.path())) {
            v.extend(std::fs::read_to_string(p.join("comm")).map(|s| s.trim().to_string()));
        }
    }
    v.sort();
    v.dedup();
    v
}
/// The folder a vault lies in.
fn around(src: &Path) -> PathBuf {
    src.parent().filter(|p| p.is_dir()).map_or(glib::home_dir(), Path::to_path_buf)
}
/// A vault was closed: here, by itself after a while, or by someone else.
fn gone(w: &Rc<Win>, o: &Open) {
    if inside(&o.at) {
        Ops::user().drop_mount_point(&o.at);
    }
    w.leave_to(&o.at, &around(&o.src));
    crate::sidebar::fill(w);
}
/// Watches vaults open and close, for as long as the window is there.
pub fn watch(w: &Rc<Win>) {
    use std::os::fd::IntoRawFd;
    let Ok(f) = std::fs::File::open("/proc/self/mountinfo") else { return };
    let (w, before) = (Rc::downgrade(w), RefCell::new(open()));
    // the file lives as long as the program, like the few windows it has
    glib::source::unix_fd_add_local(f.into_raw_fd(), glib::IOCondition::PRI | glib::IOCondition::ERR, move |_, _| {
        let Some(w) = w.upgrade() else { return glib::ControlFlow::Break };
        let now = open();
        let was = before.replace(now.clone());
        if was != now {
            for o in was.iter().filter(|o| !now.contains(o)) {
                gone(&w, o);
                w.toast(&trn("vl_locked", format::isolate(&name(&o.src))));
            }
            crate::sidebar::fill(&w);
        }
        glib::ControlFlow::Continue
    });
}

/// "Lock with a password": files into an encrypted ZIP.
pub fn zip(w: &Rc<Win>, p: Vec<PathBuf>) {
    let Some(first) = p.first() else { return };
    let d = Dialog::ask(&w.window, tr("lz_title"), tr("lz_note"));
    head(&d.body, "name");
    let e = gtk::Entry::new();
    let n = match &p[..] {
        [x] if !x.is_dir() => x.file_stem(),
        [x] => x.file_name(),
        _ => first.parent().and_then(|d| d.file_name()),
    };
    e.set_text(&n.map_or("archive".into(), |n| n.to_string_lossy()));
    e.set_activates_default(true);
    describe(&e, tr("name"));
    let row = hbox(8);
    row.append(&field(&e));
    row.append(&css(label(&format::ltr(".zip")), "dim"));
    d.body.append(&row);
    let (a, b) = (password(&d.body, "password"), password(&d.body, "vl_again"));
    let drop = gtk::CheckButton::with_label(tr("lz_drop"));
    drop.set_margin_top(6);
    d.body.append(&drop);
    let note = css(wrap_label(tr("lz_drop_note")), "dim small");
    note.set_width_chars(40);
    drop.bind_property("active", &note, "visible").sync_create().build();
    d.body.append(&note);
    small(&d.body, "ar_password_note");
    let bad = css(wrap_label(""), "warn");
    bad.set_visible(false);
    d.body.append(&bad);
    let (w, dw, e2, a2) = (w.clone(), d.window.clone(), e.clone(), a.clone());
    let go = css(button("", Some(tr("lz_go")), "", move || {
        let n = e2.text().trim().to_string();
        let n = n.strip_suffix(".zip").unwrap_or(&n);
        let r = if crate::ops::valid_name(n) { agreed(&a2, &b) } else { Err("bad_name") };
        match r {
            Ok(pw) => {
                work::lock_up(&w, p.clone(), format!("{n}.zip"), pw, drop.is_active());
                dw.close();
            }
            Err(k) => {
                bad.set_text(tr(k));
                bad.set_visible(true);
            }
        }
    }), "go");
    d.buttons.append(&go);
    d.window.set_default_widget(Some(&go));
    d.cancel();
    d.window.present();
    a.grab_focus();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn open_vaults_are_found() {
        let src = Path::new("/home/x/כספת, a%20b");
        let l = format!("22 1 8:1 / / rw - ext4 /dev/sda1 rw\n57 29 0:43 / /run/user/1000/klasor/a\\040b rw,nosuid - fuse.gocryptfs {} rw\n58 29 0:44 / /x rw shared:3 - fuse.gocryptfs /plain\\040one rw\n", tame(src));
        let v = parse(l.as_bytes());
        assert_eq!(v, [Open { src: src.into(), at: "/run/user/1000/klasor/a b".into() }, Open { src: "/plain one".into(), at: "/x".into() }]);
        assert!(tame(src).is_ascii() && !tame(src).contains([',', ' ']));
    }
    #[test]
    fn nothing_is_written_beside_a_vault() {
        let p = root().join("no such vault/a");
        assert!(astray(&p) && !astray(Path::new("/home/x")) && !astray(root()));
        let o = Ops::user();
        assert!(o.new_folder(p.parent().unwrap(), "x").is_err());
        assert!(!p.parent().unwrap().exists());
    }
}
