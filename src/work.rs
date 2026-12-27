//! Everything the user does to files, between the buttons and `ops`:
//! questions, progress, the clipboard, dropping, and undo.

use crate::config;
use crate::format;
use crate::i18n::{count, tr, trn};
use crate::ops::{self, Fault, Job, Ops, Risk, Step};
use crate::system;
use crate::ui::*;
use crate::window::Win;
use gtk::prelude::*;
use crate::{diff, pack, pick, tags, vault};
use gtk::{gdk, glib};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

const MIME: &str = "x-special/gnome-copied-files";
type Bad = Vec<(PathBuf, Fault)>;
#[derive(Default)]
pub struct Report {
    pub steps: Vec<Step>,
    pub bad: Bad,
    /// Names that the drive did not take as they were: before, and now.
    pub fitted: Vec<(String, String)>,
}
/// What was done, when it was finished, and what to call it.
type Past = (Vec<Step>, std::time::SystemTime, What);
/// A name for something that was done, in the words of now: the key of its
/// kind, the one name it was about, and how many there were.
#[derive(Clone)]
struct What(&'static str, Option<PathBuf>, usize);
impl What {
    fn of(s: &[Step]) -> What {
        let trash = |p: &Path| p.ancestors().any(|a| Ops::user().is_trash(a));
        let kind = |s: &Step| match s {
            Step::Moved { from, .. } if trash(from) => "u_restore",
            Step::Moved { from, to } if from.parent() == to.parent() => "u_rename",
            Step::Moved { .. } => "u_move",
            Step::Made { .. } => "u_make",
            Step::Trashed { .. } => "u_trash",
            Step::Mode { .. } => "u_mode",
            Step::Tags { .. } => "u_tags",
        };
        // replacing puts away what was there; it is the new one that counts
        let mut v: Vec<&Step> = s.iter().filter(|s| !matches!(s, Step::Trashed { .. })).collect();
        if v.is_empty() {
            v = s.iter().collect();
        }
        let k = v.first().map_or("u_other", |s| kind(s));
        let name = match &v[..] {
            [Step::Moved { from, to }] => Some(if k == "u_restore" { to } else { from }),
            [Step::Made { path } | Step::Mode { path, .. } | Step::Tags { path, .. }] => Some(path),
            [Step::Trashed { from, .. }] => Some(from),
            _ => None,
        };
        What(if v.iter().all(|s| kind(s) == k) { k } else { "u_other" }, name.cloned(), v.len())
    }
    fn say(&self) -> String {
        // short enough for a menu
        let name = |p: &PathBuf| {
            let n = short(p);
            format::isolate(&if n.chars().count() > 30 { format!("{}…", n.chars().take(28).collect::<String>()) } else { n })
        };
        trn(self.0, self.1.as_ref().map_or_else(|| count("item1", "items", self.2), name))
    }
}
/// "Undo: move of a.txt"
pub fn undo_name(redo: bool) -> String {
    let what = (if redo { &REDO } else { &UNDO }).with_borrow(|u| u.last().map(|l| l.2.say()));
    let k = tr(if redo { "redo" } else { "undo" });
    what.map_or(k.into(), |w| format!("{k}: {w}"))
}
thread_local! {
    static UNDO: RefCell<Vec<Past>> = const { RefCell::new(vec![]) };
    static REDO: RefCell<Vec<Past>> = const { RefCell::new(vec![]) };
    static CUT: RefCell<HashSet<PathBuf>> = RefCell::default();
    static BUSY: RefCell<Vec<Arc<AtomicBool>>> = const { RefCell::new(vec![]) };
}
pub fn can_undo() -> bool {
    UNDO.with_borrow(|u| !u.is_empty())
}
pub fn can_redo() -> bool {
    REDO.with_borrow(|u| !u.is_empty())
}
pub fn is_cut(p: &Path) -> bool {
    CUT.with_borrow(|c| c.contains(p))
}
pub fn busy() -> bool {
    BUSY.with_borrow(|b| !b.is_empty())
}
pub fn stop_all() {
    BUSY.with_borrow(|b| b.iter().for_each(|s| s.store(true, Ordering::Relaxed)));
}
fn remember(s: Vec<Step>) {
    if !s.is_empty() {
        UNDO.with_borrow_mut(|u| {
            let what = What::of(&s);
            u.push((s, std::time::SystemTime::now(), what));
            if u.len() > 100 {
                u.remove(0);
            }
        });
        REDO.with_borrow_mut(|r| r.clear());
    }
}

/// Names a group for a sentence: the one name, or how many.
fn say(p: &[PathBuf]) -> String {
    match p {
        [x] => format::isolate(&short(x)),
        _ => count("item1", "items", p.len()),
    }
}
fn short(p: &Path) -> String {
    let n = p.file_name().map_or("/".into(), |s| s.to_string_lossy().into_owned());
    if n.chars().count() > 60 { format!("{}…", n.chars().take(58).collect::<String>()) } else { n }
}
pub fn why(f: &Fault) -> String {
    use std::io::ErrorKind::*;
    tr(match f {
        Fault::NoSpace => "f_space",
        Fault::Inside => "f_inside",
        Fault::Special => "f_special",
        Fault::Protected => "never",
        Fault::NoTrash => "no_trash",
        Fault::Stopped => "stopped",
        Fault::Password => "f_password",
        Fault::Locked => "f_locked",
        Fault::Archive(m) if !m.is_empty() => return format!("{} ({})", tr("f_archive"), format::ltr(m)),
        Fault::Archive(_) => "f_archive",
        Fault::Outside => "f_outside",
        Fault::NoModes => "f_modes",
        Fault::Closed => "f_closed",
        Fault::Unlike => "f_unlike",
        Fault::Changed => "f_changed",
        Fault::Huge => "f_huge",
        Fault::Astray(e, v) => return format!("{}\n{}", why(e), trn("f_astray", v.iter().map(|p| system::shown(p)).collect::<Vec<_>>().join("\n"))),
        Fault::Command(m) => return format!("\n{}", format::isolate(m)),
        Fault::Io(e) => match e.kind() {
            PermissionDenied => "f_denied",
            NotFound => "f_gone",
            AlreadyExists => "f_taken",
            InvalidInput => "f_name",
            ReadOnlyFilesystem => "f_readonly",
            _ => return format!("{} ({})", tr("f_other"), format::ltr(&e.to_string())),
        },
    })
    .into()
}
fn complain(w: &Rc<Win>, bad: &Bad) {
    complain_as(w, tr("failed"), bad)
}
fn complain_as(w: &Rc<Win>, title: &str, bad: &Bad) {
    let real: Vec<_> = bad.iter().filter(|b| !matches!(b.1, Fault::Stopped)).collect();
    if real.is_empty() {
        if !bad.is_empty() {
            w.toast(tr("stopped"));
        }
        return;
    }
    let d = Dialog::new(&w.window, title, 480);
    for (p, f) in real.iter().take(8) {
        let l = wrap_label(&format!("{}: {}", format::isolate(&short(p)), why(f)));
        l.set_width_chars(36);
        d.body.append(&l);
    }
    if real.len() > 8 {
        d.body.append(&css(label(&format!("… +{}", real.len() - 8)), "dim"));
    }
    d.go(tr("close"), || {});
    d.window.present();
}

/// Adds to what was just said that names had to change.
fn tell_fitted(w: &Rc<Win>, v: &[(String, String)]) {
    let Some((was, now)) = v.first() else { return };
    let t = match v.len() {
        1 => tr("fitted1").replace("{a}", &format::isolate(was)).replace("{b}", &format::isolate(now)),
        n => trn("fitted", n).replace("{b}", &format::isolate(now)),
    };
    w.toast_more(&t);
}

/// Runs `f` on a thread of its own, with a progress line that can stop it.
/// `total` counts the bytes to expect, or gives 0 when that is unknown.
pub fn run(
    w: &Rc<Win>,
    title: String,
    total: impl FnOnce(&AtomicBool) -> u64 + Send + 'static,
    f: impl FnOnce(&Ops, &Job, u64) -> Report + Send + 'static,
    then: impl FnOnce(&Rc<Win>, Report) + 'static,
) {
    run_at(w, &w.jobs, title, total, f, then)
}
fn run_at(
    w: &Rc<Win>,
    jobs: &gtk::Box,
    title: String,
    total: impl FnOnce(&AtomicBool) -> u64 + Send + 'static,
    f: impl FnOnce(&Ops, &Job, u64) -> Report + Send + 'static,
    then: impl FnOnce(&Rc<Win>, Report) + 'static,
) {
    let stop = Arc::new(AtomicBool::new(false));
    let (done, all) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
    BUSY.with_borrow_mut(|b| b.push(stop.clone()));
    // keeps the program alive until the files are in order
    let hold = w.window.application().map(|a| a.hold());
    let (tx, rx) = async_channel::bounded(1);
    let ops = Ops::user();
    let (s, d, a) = (stop.clone(), done.clone(), all.clone());
    std::thread::spawn(move || {
        a.store(total(&s), Ordering::Relaxed);
        let bytes = |n| {
            d.fetch_add(n, Ordering::Relaxed);
        };
        let mut r = f(&ops, &Job { stop: &s, bytes: &bytes }, a.load(Ordering::Relaxed));
        r.fitted = std::mem::take(&mut *ops.fitted.lock().unwrap());
        tags::follow(&r.steps);
        tags::save();
        let _ = tx.send_blocking(r);
    });

    let line = vbox(0);
    let top = hbox(12);
    let l = name_label(&title);
    l.set_hexpand(true);
    l.set_max_width_chars(34);
    top.append(&l);
    let st = stop.clone();
    top.append(&button("", Some(tr("stop")), "", move || st.store(true, Ordering::Relaxed)));
    let bar = gtk::ProgressBar::new();
    line.append(&top);
    line.append(&bar);
    line.set_size_request(320, -1);
    let running = Rc::new(Cell::new(true));
    let (r2, box_, line2) = (running.clone(), jobs.clone(), line.clone());
    let begun = std::time::Instant::now();
    glib::timeout_add_local(std::time::Duration::from_millis(120), move || {
        if !r2.get() {
            return glib::ControlFlow::Break;
        }
        // short jobs finish without a flicker
        if line2.parent().is_none() && begun.elapsed().as_millis() > 450 {
            box_.append(&line2);
            box_.set_visible(true);
        }
        match all.load(Ordering::Relaxed) {
            0 => bar.pulse(),
            t => bar.set_fraction((done.load(Ordering::Relaxed) as f64 / t as f64).min(1.)),
        }
        glib::ControlFlow::Continue
    });
    let (w, jobs) = (w.clone(), jobs.clone());
    glib::spawn_future_local(async move {
        let r = rx.recv().await;
        running.set(false);
        if line.parent().is_some() {
            jobs.remove(&line);
        }
        jobs.set_visible(jobs.first_child().is_some());
        BUSY.with_borrow_mut(|b| b.retain(|x| !Arc::ptr_eq(x, &stop)));
        // a closed channel means the thread broke; the folders still show the truth
        let mut r = r.unwrap_or_else(|_| Report { bad: vec![(PathBuf::from("/"), Fault::Io(std::io::Error::other("internal error")))], ..Report::default() });
        let any = !r.steps.is_empty() && config::get(|c| !c.vaults.is_empty());
        vault::follow(&r.steps);
        let fitted = std::mem::take(&mut r.fitted);
        then(&w, r);
        tell_fitted(&w, &fitted);
        if any {
            // one may have gone, or come back
            crate::sidebar::fill(&w);
        }
        w.files_changed();
        drop(hold);
    });
}

/// Nothing changes inside an archive, and nothing can be put into the list of
/// recent files. Says so, if any of these are there.
fn sealed(w: &Rc<Win>, p: &[PathBuf]) -> bool {
    if p.iter().any(|p| p.parent().is_some_and(system::is_list)) {
        w.toast(tr("re_sealed"));
        return true;
    }
    let is = p.iter().any(|p| p.parent().is_some_and(|d| pack::split(d).is_some()));
    if is {
        w.toast(tr("ar_sealed"));
    }
    is
}

// ---- archives ----

/// An archive, and which of its items are meant (none: all of them).
type Part = (PathBuf, Vec<PathBuf>);
/// Where files taken out only to be opened or copied lie for a while.
pub fn glances() -> PathBuf {
    glib::user_cache_dir().join("klasor/peek")
}
/// The same for archives in a vault: in memory, and for this user alone.
pub fn glances_of_vaults() -> PathBuf {
    glib::user_runtime_dir().join("klasor-peek")
}
fn parts(p: &[PathBuf]) -> Vec<Part> {
    let mut v: Vec<Part> = vec![];
    for (a, i) in p.iter().filter_map(|p| pack::split(p)) {
        match v.iter_mut().find(|x| x.0 == a) {
            Some(x) => x.1.push(i),
            None => v.push((a, vec![i])),
        }
    }
    v
}
fn ask_password(w: &Rc<Win>, name: &Path, wrong: bool, go: impl Fn(&Rc<Win>, String) + 'static) {
    let d = Dialog::ask(&w.window, &trn("ar_locked", format::isolate(&short(name))), tr(if wrong { "ar_wrong" } else { "ar_ask" }));
    let e = gtk::PasswordEntry::new();
    e.set_show_peek_icon(true);
    e.set_activates_default(true);
    describe(&e, tr("password"));
    d.body.append(&e);
    let (w, f) = (w.clone(), e.clone());
    d.go(tr("ok"), move || go(&w, f.text().into()));
    d.cancel();
    d.window.present();
    e.grab_focus();
}
type Taken = Rc<dyn Fn(&Rc<Win>, Vec<PathBuf>)>;
/// Takes archives apart: each beside itself, into `dir`, or into the cache.
fn take_out(w: &Rc<Win>, v: Vec<Part>, to: To, pw: Option<String>, then: Taken) {
    if v.is_empty() {
        return;
    }
    let names: Vec<PathBuf> = v.iter().map(|x| x.0.clone()).collect();
    let title = trn("work_unpack", say(&names));
    let (v2, to2, pw2) = (v.clone(), to.clone(), pw.clone());
    run(w, title, move |_| names.iter().map(|a| a.metadata().map_or(0, |m| m.len())).sum(), move |o, j, _| {
        let mut r = Report::default();
        for (a, only) in v2 {
            let x = match &to2 {
                To::Cache => o.glance(&a, &only, &if vault::inside(&a) { glances_of_vaults() } else { glances() }, pw2.as_deref(), j).map(|p| (p.into_iter().map(|path| Step::Made { path }).collect(), vec![])),
                To::Beside => o.unpack(&a, &only, a.parent().unwrap(), pw2.as_deref(), j),
                To::Dir(d) => o.unpack(&a, &only, d, pw2.as_deref(), j),
            };
            match x {
                Ok((s, out)) => {
                    r.steps.extend(s);
                    r.bad.extend(out.into_iter().map(|n| (n.into(), Fault::Outside)));
                }
                Err(e) => {
                    let stop = matches!(e, Fault::Stopped);
                    r.bad.push((a, e));
                    if stop {
                        break;
                    }
                }
            }
        }
        r
    }, move |w, r| {
        let new: Vec<PathBuf> = r.steps.iter().filter_map(|s| match s { Step::Made { path } => Some(path.clone()), _ => None }).collect();
        if !matches!(to, To::Cache) {
            remember(r.steps);
        }
        if !new.is_empty() {
            then(w, new);
        }
        let (locked, bad): (Bad, Bad) = r.bad.into_iter().partition(|b| matches!(b.1, Fault::Password));
        if let Some((first, _)) = locked.first() {
            let again: Vec<Part> = v.into_iter().filter(|p| locked.iter().any(|b| b.0 == p.0)).collect();
            ask_password(w, first, pw.is_some(), move |w, p| take_out(w, again.clone(), to.clone(), Some(p), then.clone()));
        }
        complain(w, &bad);
    });
}
#[derive(Clone)]
enum To {
    Beside,
    Dir(PathBuf),
    Cache,
}
pub fn extract_here(w: &Rc<Win>, a: Vec<PathBuf>) {
    take_out(w, a.into_iter().map(|a| (a, vec![])).collect(), To::Beside, None, Rc::new(|w, new| {
        w.toast_undo(tr("done_unpack"));
        let dir = new[0].parent().unwrap().to_path_buf();
        // from inside the archive, out to where its contents are now
        if w.in_archive() {
            w.go_to_file(&new[0]);
            return w.select_in(&dir, new);
        }
        w.select_near(&dir, new);
    }));
}
/// Extracts beside the archive, and goes into the new folder if asked to.
pub fn extract_open(w: &Rc<Win>, a: PathBuf, enter: bool) {
    let from = w.dir();
    take_out(w, vec![(a, vec![])], To::Beside, None, Rc::new(move |w, new| {
        let dir = new[0].parent().unwrap().to_path_buf();
        if let (false, [one]) = (enter, &new[..]) {
            w.toast_undo(&trn("done_unpack_to", format::isolate(&short(one))));
        } else {
            w.toast_undo(tr("done_unpack"));
        }
        // whoever has moved on during a long one is left where they are
        if enter && new.len() == 1 && new[0].is_dir() && w.dir() == from {
            w.go(&new[0]);
        } else {
            w.select_near(&dir, new);
        }
    }));
}
fn extract_into(w: &Rc<Win>, v: Vec<Part>) {
    let mut r = pick::Request::new(pick::Kind::Open { many: false, dirs: true }, tr("extract_title"));
    r.accept = Some(tr("extract_btn").into());
    r.dir = v.first().and_then(|x| x.0.parent()).map(Into::into);
    let win = w.clone();
    pick::ask_from(w.window.upcast_ref(), r, move |p| {
        let Some(d) = p.into_iter().next() else { return };
        let go = move |w: &Rc<Win>, d: &Path| {
            let to = d.to_path_buf();
            take_out(w, v.clone(), To::Dir(d.into()), None, Rc::new(move |w, new| {
                w.toast_undo(&trn("done_unpack_to", format::isolate(&system::title(&to))));
                w.select_in(&to, new);
            }));
        };
        if vault::is(&d) { vault::enter(&win, &d, go) } else { go(&win, &d) }
    });
}
pub fn extract_to(w: &Rc<Win>, a: Vec<PathBuf>) {
    extract_into(w, a.into_iter().map(|a| (a, vec![])).collect());
}
/// Some of the things inside the archive that is open.
pub fn extract_picked(w: &Rc<Win>, p: Vec<PathBuf>) {
    if !p.is_empty() {
        extract_into(w, parts(&p));
    }
}
pub fn copy_out(w: &Rc<Win>, p: Vec<PathBuf>) {
    take_out(w, parts(&p), To::Cache, None, Rc::new(|w, new| put(w, new, false)));
}
pub fn open_packed(w: &Rc<Win>, e: &crate::files::Entry) {
    take_out(w, parts(std::slice::from_ref(&e.path)), To::Cache, None, Rc::new(|w, new| {
        let e = crate::files::Entry::new(new[0].clone());
        // an archive within the archive opens the same way
        if pack::is_archive(&e.name) { w.go(&e.path) } else { w.launch(&e) }
    }));
}
pub fn compress(w: &Rc<Win>, p: Vec<PathBuf>, name: String, kind: pack::Kind, pw: Option<String>) {
    let Some(dir) = p.first().and_then(|p| p.parent()).map(|d| d.to_path_buf()) else { return };
    let (p2, d2) = (p.clone(), dir.clone());
    run(w, trn("work_pack", say(&p)), move |stop| p2.iter().map(|p| ops::weigh(p, stop)).sum(), move |o, j, _| {
        let mut r = Report::default();
        match o.pack(&p, &dir, &name, kind, pw.as_deref(), j) {
            Ok(s) => r.steps.push(s),
            Err(e) => r.bad.push((dir.join(name), e)),
        }
        r
    }, move |w, r| {
        if let [Step::Made { path }] = &r.steps[..] {
            w.toast_undo(&trn("done_pack", format::isolate(&short(path))));
            w.select_near(&d2, vec![path.clone()]);
        }
        remember(r.steps);
        complain(w, &r.bad);
    });
}
/// Files into an archive with a password; `drop` puts the originals in the
/// trash once the archive was read back and holds the same.
pub fn lock_up(w: &Rc<Win>, p: Vec<PathBuf>, name: String, pw: String, drop: bool) {
    if sealed(w, &p) {
        return;
    }
    let Some(dir) = p.first().and_then(|p| p.parent()).map(|d| d.to_path_buf()) else { return };
    let all = p.clone();
    let go = move |w: &Rc<Win>| {
        let (p, p2, d2, dir, name, pw) = (p.clone(), p.clone(), dir.clone(), dir.clone(), name.clone(), pw.clone());
        run(w, trn("work_lock", say(&p)), move |stop| p2.iter().map(|p| ops::weigh(p, stop)).sum::<u64>() * if drop { 2 } else { 1 }, move |o, j, _| {
            let mut r = Report::default();
            let zip = match o.pack(&p, &dir, &name, pack::Kind::Zip, Some(&pw), j) {
                Ok(s) => s,
                Err(e) => {
                    r.bad.push((dir.join(name), e));
                    return r;
                }
            };
            let Step::Made { path } = &zip else { return r };
            let path = path.clone();
            r.steps.push(zip);
            if !drop {
                return r;
            }
            match o.holds(&path, &p, &pw, j) {
                Ok(true) => for x in p {
                    match o.trash(&x) {
                        Ok(s) => r.steps.push(s),
                        Err(e) => r.bad.push((x, e)),
                    }
                },
                Ok(false) => r.bad.push((path, Fault::Unlike)),
                Err(e) => r.bad.push((path, e)),
            }
            r
        }, move |w, r| {
            if let Some(Step::Made { path }) = r.steps.first() {
                w.toast_undo(&trn("lz_done", format::isolate(&short(path))));
                w.select_near(&d2, vec![path.clone()]);
            }
            remember(r.steps);
            or_for_good(w, r.bad);
        });
    };
    // the originals leave their place
    if drop { careful(w, &all, go) } else { go(w) }
}

/// Stops at system folders and asks about sensitive ones before `go`.
fn careful(w: &Rc<Win>, p: &[PathBuf], go: impl Fn(&Rc<Win>) + 'static) {
    careful_of(w, p, Rc::new(go))
}
fn careful_of(w: &Rc<Win>, p: &[PathBuf], go: Rc<dyn Fn(&Rc<Win>)>) {
    // an open vault would lose the ground under its feet
    if let Some(v) = vault::under(p).into_iter().next() {
        let d = Dialog::ask(&w.window, &trn("vl_first", format::isolate(&vault::name(&v.src))), tr("vl_first_note"));
        let (w, p) = (w.clone(), p.to_vec());
        d.go(tr("vl_first_go"), move || {
            let (p, go) = (p.clone(), go.clone());
            vault::lock(&w, &v.at, move |w| careful_of(w, &p, go.clone()))
        });
        d.cancel();
        return d.window.present();
    }
    let o = Ops::user();
    let of = |r: Risk| p.iter().filter(|p| o.risk(p) == r).cloned().collect::<Vec<_>>();
    let never = of(Risk::Never);
    if !never.is_empty() {
        let d = Dialog::ask(&w.window, tr("never"), &trn("never_note", say(&never)));
        d.go(tr("close"), || {});
        return d.window.present();
    }
    let care = of(Risk::Careful);
    if care.is_empty() {
        return go(w);
    }
    let d = Dialog::ask(&w.window, tr("care"), &trn("care_note", say(&care)));
    let w = w.clone();
    // Enter keeps everything as it is
    d.go(tr("cancel"), || {});
    d.button(tr("care_go"), "", move || go(&w));
    d.window.present();
}

pub fn trash(w: &Rc<Win>, p: Vec<PathBuf>) {
    if sealed(w, &p) {
        return;
    }
    if p.is_empty() {
        return;
    }
    if p[0].parent().is_some_and(|d| Ops::user().is_trash(d)) {
        return delete(w, p);
    }
    let p2 = p.clone();
    careful(w, &p, move |w| {
        let (w2, p) = (w.clone(), p2.clone());
        let go = move || trash_now(&w2, p.clone());
        if let Some(v) = vault::among(&p2) {
            let d = Dialog::ask(&w.window, &trn("vl_trash_ask", format::isolate(&vault::name(&v))), tr("vl_trash_note"));
            d.go(tr("cancel"), || {});
            d.button(tr("to_trash"), "", go);
            d.window.present();
        } else if config::get(|c| c.ask_trash) {
            let d = Dialog::ask(&w.window, tr("ask_trash"), &say(&p2));
            d.go(tr("to_trash"), go);
            d.cancel();
            d.window.present();
        } else {
            go()
        }
    });
}
fn trash_now(w: &Rc<Win>, p: Vec<PathBuf>) {
    w.leaving(&p);
    let name = say(&p);
    run(w, tr("work_other").into(), |_| 0, move |o, j, _| {
        let mut r = Report::default();
        for x in p {
            if j.stop.load(Ordering::Relaxed) {
                r.bad.push((x, Fault::Stopped));
                break;
            }
            match o.trash(&x) {
                Ok(s) => r.steps.push(s),
                Err(e) => r.bad.push((x, e)),
            }
        }
        r
    }, move |w, r| {
        if !r.steps.is_empty() {
            w.toast_undo(&trn("done_trash", name));
        }
        remember(r.steps);
        or_for_good(w, r.bad);
    });
}
/// Tells what went wrong. What only lacked a trash can be deleted for good.
fn or_for_good(w: &Rc<Win>, bad: Bad) {
    let (none, bad): (Bad, Bad) = bad.into_iter().partition(|b| matches!(b.1, Fault::NoTrash));
    if !bad.is_empty() {
        complain(w, &bad);
    }
    let none: Vec<_> = none.into_iter().map(|b| b.0).collect();
    if !none.is_empty() {
        let d = Dialog::ask(&w.window, tr("no_trash"), &trn("no_trash_note", say(&none)));
        d.go(tr("cancel"), || {});
        let w = w.clone();
        d.button(tr("delete_perm"), "bad", move || confirmed_delete(&w, none.clone()));
        d.window.present();
    }
}
pub fn delete(w: &Rc<Win>, p: Vec<PathBuf>) {
    if sealed(w, &p) {
        return;
    }
    if p.is_empty() {
        return;
    }
    let p2 = p.clone();
    careful(w, &p, move |w| confirm_delete(w, p2.clone()));
}
fn confirm_delete(w: &Rc<Win>, p: Vec<PathBuf>) {
    let there = p[0].parent().is_some_and(|d| Ops::user().is_trash(d));
    let d = Dialog::ask(&w.window, tr("ask_delete"), &trn(if there { "ask_empty_note" } else { "ask_delete_note" }, say(&p)));
    d.go(tr("cancel"), || {});
    let w2 = w.clone();
    let p2 = p.clone();
    d.button(tr("delete_perm"), "bad", move || confirmed_delete(&w2, p2.clone()));
    d.window.present();
}
/// Last gate before deleting: a sensitive folder has to be typed by name.
fn confirmed_delete(w: &Rc<Win>, p: Vec<PathBuf>) {
    let o = Ops::user();
    let Some(s) = p.iter().find(|x| o.risk(x) >= Risk::Careful || vault::is(x)) else { return delete_now(w, p) };
    let name = s.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let d = Dialog::ask(&w.window, tr(if vault::is(s) { "vl_care" } else { "care" }), &trn("care_type", format::isolate(&name)));
    let e = gtk::Entry::new();
    d.body.append(&field(&e));
    d.go(tr("cancel"), || {});
    let w = w.clone();
    let b = d.button(tr("delete_perm"), "bad", move || delete_now(&w, p.clone()));
    b.set_sensitive(false);
    e.connect_changed(move |e| b.set_sensitive(e.text().trim() == name.trim()));
    d.window.present();
    e.grab_focus();
}
fn delete_now(w: &Rc<Win>, p: Vec<PathBuf>) {
    w.leaving(&p);
    run(w, trn("work_delete", say(&p)), |_| 0, move |o, j, _| {
        let mut r = Report::default();
        for x in p {
            if j.stop.load(Ordering::Relaxed) {
                r.bad.push((x, Fault::Stopped));
                break;
            }
            if let Err(e) = o.delete(&x) {
                r.bad.push((x, e));
            }
        }
        r
    }, |w, r| if r.bad.is_empty() { w.toast(tr("done_delete")) } else { complain(w, &r.bad) });
}
pub fn empty_trash(w: &Rc<Win>, dir: &Path) {
    let p: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
    if p.is_empty() {
        return;
    }
    let d = Dialog::ask(&w.window, tr("ask_empty"), &trn("ask_empty_note", count("item1", "items", p.len())));
    d.go(tr("cancel"), || {});
    let w = w.clone();
    d.button(tr("empty_trash"), "bad", move || delete_now(&w, p.clone()));
    d.window.present();
}
pub fn restore(w: &Rc<Win>, p: Vec<PathBuf>) {
    if p.is_empty() {
        return;
    }
    let name = say(&p);
    run(w, tr("work_other").into(), |_| 0, move |o, j, _| {
        let mut r = Report::default();
        for x in p {
            match o.restore(&x, j) {
                Ok(s) => r.steps.push(s),
                Err(e) => r.bad.push((x, e)),
            }
        }
        r
    }, move |w, r| {
        if !r.steps.is_empty() {
            w.toast(&trn("done_restore", name));
        }
        // its note in the trash is gone, so undo simply trashes it again
        remember(r.steps.into_iter().map(|s| match s { Step::Moved { to, .. } => Step::Made { path: to }, s => s }).collect());
        complain(w, &r.bad);
    });
}

pub fn transfer(w: &Rc<Win>, src: Vec<PathBuf>, dir: PathBuf, copy: bool) {
    if let Some(t) = tags::of_page(&dir) {
        // dropped on a tag: they get it, and stay where they are
        return tag(w, src, t, true);
    }
    if vault::is(&dir) {
        // into the vault, not among its encrypted files
        return vault::enter(w, &dir, move |w, at| transfer(w, src.clone(), at.into(), copy));
    }
    if sealed(w, &[dir.join("x")]) || sealed(w, &src) {
        return;
    }
    let o = Ops::user();
    if o.is_trash(&dir) {
        // dropping on the trash means deleting
        if !copy {
            trash(w, src);
        }
        return;
    }
    let src: Vec<_> = src.into_iter().filter(|p| copy || p.parent() != Some(&dir)).collect();
    if src.is_empty() {
        return;
    }
    let go = move |w: &Rc<Win>, src: Vec<PathBuf>| {
        let o = Ops::user();
        let there = |p: &PathBuf| o.landing(p, &dir).filter(|t| ops::exists(t));
        let clash: Vec<_> = src.iter().filter(|p| p.parent() != Some(&dir) && there(p).is_some()).cloned().collect();
        if clash.is_empty() {
            return transfer_now(w, src, dir.clone(), copy, false);
        }
        let head = if clash.len() == 1 { trn("clash1", say(&clash)) } else { trn("clashes", clash.len()) };
        let d = Dialog::ask(&w.window, &head, tr(if Ops::user().has_trash(&dir) { "clash_note" } else { "clash_note_hard" }));
        let (a, s, t) = (w.clone(), src.clone(), dir.clone());
        d.go(tr("keep_both"), move || transfer_now(&a, s.clone(), t.clone(), copy, false));
        if clash.iter().any(|p| there(p).is_some_and(|t| crate::diff::mergeable(p, &t))) {
            let l = css(wrap_label(tr("merge_note")), "dim");
            l.set_width_chars(36);
            d.body.append(&l);
            let (a, s, t) = (w.clone(), src.clone(), dir.clone());
            d.button(tr("merge"), "", move || merge(&a, s.clone(), t.clone(), copy));
        }
        let (a, s, t) = (w.clone(), src.clone(), dir.clone());
        d.button(tr("replace"), "", move || transfer_now(&a, s.clone(), t.clone(), copy, true));
        let (a, t) = (w.clone(), dir.clone());
        d.button(tr("skip"), "", move || {
            let s: Vec<_> = src.iter().filter(|p| !clash.contains(p)).cloned().collect();
            if !s.is_empty() {
                transfer_now(&a, s, t.clone(), copy, false)
            }
        });
        d.window.present();
    };
    if copy {
        go(w, src)
    } else {
        let s2 = src.clone();
        careful(w, &src, move |w| go(w, s2.clone()))
    }
}
/// Puts folders into those of the same name, once it is known what is there.
fn merge(w: &Rc<Win>, src: Vec<PathBuf>, dir: PathBuf, copy: bool) {
    let plan: Arc<Mutex<diff::Merge>> = Arc::default();
    let (p2, s2, d2) = (plan.clone(), src.clone(), dir.clone());
    run(w, tr("merge_look").into(), |_| 0, move |o, j, _| {
        let mut m = diff::merge(&s2, &d2, |p, d| o.landing(p, d), j.stop);
        let mut r = Report { bad: m.bad.drain(..).map(|(p, e)| (p, e.into())).collect(), ..Report::default() };
        if j.stop.load(Ordering::Relaxed) {
            r.bad.push((d2, Fault::Stopped));
        }
        *p2.lock().unwrap() = m;
        r
    }, move |w, r| {
        // half a look is no ground to act on
        if !r.bad.is_empty() {
            return complain(w, &r.bad);
        }
        let m = Rc::new(std::mem::take(&mut *plan.lock().unwrap()));
        if m.clash.is_empty() {
            return merge_go(w, &src, &dir, copy, &m, None, false);
        }
        let from: Vec<PathBuf> = m.clash.iter().map(|x| x.0.clone()).collect();
        let head = if from.len() == 1 { trn("merge1", say(&from)) } else { trn("merges", from.len()) };
        let o = Ops::user();
        let mut dirs: Vec<PathBuf> = m.clash.iter().map(|x| x.1.clone()).collect();
        dirs.dedup();
        let d = Dialog::ask(&w.window, &head, tr(if dirs.iter().all(|d| o.has_trash(d)) { "clash_note" } else { "clash_note_hard" }));
        if from.len() > 1 {
            let mut l: Vec<String> = from.iter().take(6).map(|p| format::isolate(&short(p))).collect();
            if from.len() > 6 {
                l.push(format!("… +{}", from.len() - 6));
            }
            d.body.append(&css(wrap_label(&l.join("\n")), "dim"));
        }
        let act = |replace: Option<bool>| {
            let (w, src, dir, m, dirs) = (w.clone(), src.clone(), dir.clone(), m.clone(), dirs.clone());
            move || {
                let (src, dir, m) = (src.clone(), dir.clone(), m.clone());
                let go = move |w: &Rc<Win>, hard| merge_go(w, &src, &dir, copy, &m, replace, hard);
                if replace == Some(true) { old_goes(&w, &dirs, go) } else { go(&w, false) }
            }
        };
        d.go(tr("keep_both"), act(Some(false)));
        d.button(tr("replace"), "", act(Some(true)));
        d.button(tr("skip"), "", act(None));
        d.window.present();
    });
}
/// `replace` is for files that differ: the new one instead of the old, both,
/// or, with none, only the old.
fn merge_go(w: &Rc<Win>, src: &[PathBuf], dir: &Path, copy: bool, m: &diff::Merge, replace: Option<bool>, for_good: bool) {
    let mut all: Vec<(PathBuf, PathBuf, bool)> = m.new.iter().map(|(p, d)| (p.clone(), d.clone(), false)).collect();
    if let Some(r) = replace {
        all.extend(m.clash.iter().map(|(p, d)| (p.clone(), d.clone(), r)));
    }
    let same: HashSet<PathBuf> = m.same.iter().cloned().collect();
    if all.is_empty() && (copy || same.is_empty()) {
        return w.toast(tr("merge_none"));
    }
    let title = trn(if copy { "work_copy" } else { "work_move" }, say(src));
    let times = if !copy && config::get(|c| c.check_moves) { 2 } else { 1 };
    let (a2, src, dir, to) = (all.clone(), src.to_vec(), dir.to_path_buf(), dir.to_path_buf());
    let names = src.iter().filter_map(|p| Ops::user().landing(p, &to)).collect::<Vec<_>>();
    if !copy {
        w.leaving(&src);
    }
    run(w, title, move |stop| {
        a2.iter().filter(|x| copy || !ops::same_drive(&x.0, &x.1)).map(|x| ops::weigh(&x.0, stop)).sum::<u64>() * times
    }, move |o, j, total| {
        let mut r = Report::default();
        if total > 0 && ops::free_space(&dir).is_some_and(|f| f < total / times) {
            r.bad.push((dir, Fault::NoSpace));
            return r;
        }
        bring_in(o, all.into_iter().map(|(from, into, replace)| Bring { from, into, replace }).collect(), copy, for_good, j, &mut r);
        if !copy && r.bad.is_empty() {
            for p in src.iter().filter(|p| ops::exists(p)) {
                let left = p.symlink_metadata().is_ok_and(|m| !m.is_dir());
                let x = if !left { o.put_away(p, &same, &mut r.steps) } else if same.contains(p) && o.has_trash(p.parent().unwrap_or(p)) { o.trash(p).map(|s| r.steps.push(s)) } else { Ok(()) };
                if let Err(e) = x {
                    r.bad.push((p.clone(), e));
                }
            }
        }
        r
    }, move |w, r| {
        if !r.steps.is_empty() {
            w.toast_undo(&trn(if copy { "done_copy" } else { "done_move" }, format::isolate(&system::title(&to))));
            w.select_in(&to, names);
        }
        remember(r.steps);
        complain(w, &r.bad);
    });
}
/// One thing to bring into a folder, and whether what has its name there goes
/// to the trash for it.
pub struct Bring {
    pub from: PathBuf,
    pub into: PathBuf,
    pub replace: bool,
}
/// Goes on at once if what is replaced in these folders can go to a trash.
/// Servers have none, so there the user is asked. `go` learns whether the old
/// files are to be removed for good.
fn old_goes(w: &Rc<Win>, dirs: &[PathBuf], go: impl Fn(&Rc<Win>, bool) + 'static) {
    let o = Ops::user();
    if dirs.iter().all(|d| o.has_trash(d)) {
        return go(w, false);
    }
    let d = Dialog::ask(&w.window, tr("replace_hard"), tr("replace_hard_note"));
    let a = w.clone();
    d.go(tr("cancel"), || {});
    d.button(tr("replace"), "bad", move || go(&a, true));
    d.window.present();
}
fn bring_in(o: &Ops, v: Vec<Bring>, copy: bool, for_good: bool, j: &Job, r: &mut Report) {
    for Bring { from: x, into: dir, replace } in v {
        if j.stop.load(Ordering::Relaxed) {
            r.bad.push((x, Fault::Stopped));
            break;
        }
        let res = if replace && o.landing(&x, &dir).is_some_and(|p| ops::exists(&p)) {
            o.replace(&x, &dir, copy, for_good && !o.has_trash(&dir), &mut r.steps, j)
        } else {
            if copy { o.copy(&x, &dir, j).map(|s| r.steps.push(s)) } else { o.move_to(&x, &dir, &mut r.steps, j) }
        };
        if let Err(e) = res {
            let stopped = matches!(e, Fault::Stopped);
            r.bad.push((x, e));
            if stopped {
                break;
            }
        }
    }
}
/// Copies differences from one folder to another that is like it. The jobs are
/// shown in `at`, the window that asked.
pub fn bring(w: &Rc<Win>, at: &gtk::Box, v: Vec<Bring>, name: &str) {
    let old: Vec<PathBuf> = v.iter().filter(|b| b.replace).filter_map(|b| Some(b.into.join(b.from.file_name()?))).collect();
    let (v, at, name) = (Cell::new(v), at.clone(), name.to_string());
    let v = Rc::new(v);
    let mut dirs: Vec<PathBuf> = old.iter().filter_map(|p| Some(p.parent()?.into())).collect();
    dirs.dedup();
    careful(w, &old, move |w| {
    let (v, at, name) = (v.clone(), at.clone(), name.clone());
    old_goes(w, &dirs, move |w, for_good| {
        let (v, name) = (v.take(), name.clone());
        let from: Vec<PathBuf> = v.iter().map(|b| b.from.clone()).collect();
        run_at(w, &at, trn("work_copy", say(&from)), move |stop| from.iter().map(|p| ops::weigh(p, stop)).sum(), move |o, j, total| {
            let mut r = Report::default();
            match v.first().map(|b| b.into.clone()) {
                Some(d) if total > 0 && ops::free_space(&d).is_some_and(|f| f < total) => r.bad.push((d, Fault::NoSpace)),
                _ => bring_in(o, v, true, for_good, j, &mut r),
            }
            r
        }, move |w, r| {
            if r.steps.iter().any(|s| matches!(s, Step::Made { .. })) {
                w.toast_undo(&trn("done_copy", format::isolate(&name)));
            }
            remember(r.steps);
            complain(w, &r.bad);
        });
    });
    });
}
fn transfer_now(w: &Rc<Win>, src: Vec<PathBuf>, dir: PathBuf, copy: bool, replace: bool) {
    if replace {
        return old_goes(w, &[dir.clone()], move |w, hard| transfer_go(w, src.clone(), dir.clone(), copy, true, hard));
    }
    transfer_go(w, src, dir, copy, false, false)
}
fn transfer_go(w: &Rc<Win>, src: Vec<PathBuf>, dir: PathBuf, copy: bool, replace: bool, for_good: bool) {
    let title = trn(if copy { "work_copy" } else { "work_move" }, say(&src));
    let (s2, d2) = (src.clone(), dir.clone());
    let to = dir.clone();
    if !copy {
        w.leaving(&src);
    }
    // a moved file is read a second time, and the line shows that too
    let times = if !copy && config::get(|c| c.check_moves) { 2 } else { 1 };
    run(w, title, move |stop| {
        // a move on the same drive is instant: nothing to measure
        s2.iter().filter(|p| copy || !ops::same_drive(p, &d2)).map(|p| ops::weigh(p, stop)).sum::<u64>() * times
    }, move |o, j, total| {
        let mut r = Report::default();
        if total > 0 && ops::free_space(&dir).is_some_and(|f| f < total / times) {
            r.bad.push((dir, Fault::NoSpace));
            return r;
        }
        let all = src.into_iter().map(|from| Bring { replace: replace && from.parent() != Some(&dir), into: dir.clone(), from }).collect();
        bring_in(o, all, copy, for_good, j, &mut r);
        r
    }, move |w, r| {
        let new: Vec<PathBuf> = r.steps.iter().filter_map(|s| match s { Step::Made { path } => Some(path), Step::Moved { to, .. } => Some(to), _ => None }).filter(|p| p.parent() == Some(&to)).cloned().collect();
        if !new.is_empty() {
            w.toast_undo(&trn(if copy { "done_copy" } else { "done_move" }, format::isolate(&system::title(&to))));
            w.select_in(&to, new);
        }
        remember(r.steps);
        complain(w, &r.bad);
    });
}
pub fn choose(w: &Rc<Win>, src: Vec<PathBuf>, copy: bool) {
    let mut r = pick::Request::new(pick::Kind::Open { many: false, dirs: true }, tr(if copy { "copy_title" } else { "move_title" }));
    r.accept = Some(tr(if copy { "copy" } else { "move_btn" }).into());
    r.dir = Some(w.dir());
    let win = w.clone();
    pick::ask_from(w.window.upcast_ref(), r, move |p| if let Some(p) = p.into_iter().next() { transfer(&win, src, p, copy) });
}

pub fn new_folder(w: &Rc<Win>) {
    if sealed(w, &[w.dir().join("x")]) {
        return;
    }
    let (o, dir) = (Ops::user(), w.dir());
    quick(w, &w.dir(), move || o.new_folder(&dir, tr("new_folder")), new_there(w));
}
/// What is done at once on a drive waits for an answer from a server, and the
/// window does not wait with it.
fn quick<T: Send + 'static>(w: &Rc<Win>, at: &Path, f: impl FnOnce() -> T + Send + 'static, then: impl FnOnce(&Rc<Win>, T) + 'static) {
    if !system::is_far(at) {
        return then(w, f());
    }
    let w = w.clone();
    glib::spawn_future_local(async move {
        if let Ok(r) = gtk::gio::spawn_blocking(f).await {
            then(&w, r)
        }
    });
}
fn new_there(w: &Rc<Win>) -> impl FnOnce(&Rc<Win>, Result<Step, Fault>) + 'static {
    let dir = w.dir();
    move |w, r| match r {
        Ok(s) if w.dir() == dir => made(w, s),
        Ok(s) => remember(vec![s]),
        Err(e) => complain(w, &vec![(dir, e)]),
    }
}
/// What a new file can start as: Klasor's own blanks and the user's templates.
pub fn new_file(w: &Rc<Win>, at: &gtk::Widget, x: f64, y: f64) {
    if sealed(w, &[w.dir().join("x")]) {
        return;
    }
    let mut r: Vec<Row> = crate::blank::KINDS.iter().map(|&(k, ext, icon)| {
        let w = w.clone();
        item(icon, tr(k), "", move || {
            let name = format!("{}.{ext}", tr(&format!("{k}_name")));
            let (o, dir) = (Ops::user(), w.dir());
            quick(&w, &w.dir(), move || o.new_file(&dir, &name, &crate::blank::make(ext)), new_there(&w));
        })
    }).collect();
    if let Some(dir) = system::templates() {
        r.push(Row::Sep);
        r.push(Row::Head(tr("templates").into()));
        for p in templates_in(&dir) {
            let w = w.clone();
            let name = format::isolate(&short(&p));
            r.push(item("documents", name, "", move || from_template(&w, p.clone())));
        }
        let w = w.clone();
        r.push(item("folder", tr("templates_open"), "", move || {
            if !dir.is_dir() {
                if let (Some(up), Some(n)) = (dir.parent(), dir.file_name().and_then(|n| n.to_str())) {
                    if let Err(e) = Ops::user().new_folder(up, n) {
                        return complain(&w, &vec![(dir.clone(), e)]);
                    }
                }
            }
            w.go(&dir);
            w.toast(tr("templates_note"));
        }));
    }
    menu(at, x, y, r);
}
/// Files right in the folder of templates, by name.
fn templates_in(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|f| f.path()).filter(|p| p.is_file() && !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.') || n.to_string_lossy().ends_with('~'))).collect();
    v.sort_by_key(|p| glib::FilenameCollationKey::from(short(p).as_str()));
    v.truncate(60);
    v
}
fn from_template(w: &Rc<Win>, p: PathBuf) {
    let (dir, p2) = (w.dir(), p.clone());
    let to = dir.clone();
    run(w, trn("work_copy", say(&[p.clone()])), move |stop| ops::weigh(&p2, stop), move |o, j, _| match o.fill_template(&p, &to, j) {
        Ok(s) => Report { steps: vec![s], ..Report::default() },
        Err(e) => Report { bad: vec![(p, e)], ..Report::default() },
    }, move |w, r| {
        complain(w, &r.bad);
        match r.steps.into_iter().next() {
            Some(s) if w.dir() == dir => made(w, s),
            s => remember(s.into_iter().collect()),
        }
    });
}
/// Something new is there, and waits for its name.
fn made(w: &Rc<Win>, s: Step) {
    let Step::Made { path } = &s else { return };
    let p = path.clone();
    remember(vec![s]);
    w.start_rename(p);
}
/// With `shy`, what was marked meanwhile stays marked.
pub fn rename(w: &Rc<Win>, p: PathBuf, name: String, shy: bool) {
    if p.file_name().is_some_and(|n| n.to_string_lossy() == name) || name.is_empty() {
        return;
    }
    careful(w, &[p.clone()], move |w| {
        let (o, p, name) = (Ops::user(), p.clone(), name.clone());
        let (o2, p2, p3) = (o.clone(), p.clone(), p.clone());
        quick(w, &p2, move || o2.rename(&p, &name), move |w, r| renamed(w, &o, &p3, r, shy))
    });
}
fn renamed(w: &Rc<Win>, o: &Ops, p2: &Path, r: Result<Step, Fault>, shy: bool) {
    match r {
        Ok(s) => {
            let Step::Moved { to, .. } = &s else { return };
            let to = to.clone();
            tags::follow(std::slice::from_ref(&s));
            vault::follow(std::slice::from_ref(&s));
            tags::save();
            // a new folder and its first name are undone together
            let fresh = UNDO.with_borrow(|u| matches!(u.last().map(|l| &l.0[..]), Some([Step::Made { path }]) if path == p2));
            if fresh {
                UNDO.with_borrow_mut(|u| {
                    let (s, l) = (vec![Step::Made { path: to.clone() }], u.last_mut().unwrap());
                    l.2 = What::of(&s);
                    l.0 = s;
                });
                w.toast(tr(if to.is_dir() { "done_folder" } else { "done_file" }));
            } else {
                remember(vec![s]);
                w.toast_undo(tr("done_rename"));
            }
            w.follow(p2, &to);
            tell_fitted(w, &std::mem::take(&mut *o.fitted.lock().unwrap()));
            w.select_in(to.parent().unwrap(), vec![to.clone()]);
            w.all().iter().for_each(|t| t.shy.set(shy));
            w.files_changed();
        }
        Err(e) => complain(w, &vec![(p2.into(), e)]),
    }
}

/// A Klasor that ended in the middle of something left things in this folder:
/// asks, once, whether to put them in order.
pub fn tidy(w: &Rc<Win>, all: &[crate::files::Entry]) {
    thread_local!(static ASKED: RefCell<HashSet<PathBuf>> = RefCell::default());
    if w.pick.is_some() || !all.iter().any(|e| e.name.starts_with(".klasor-")) {
        return;
    }
    let v: Vec<ops::Left> = all.iter().filter_map(|e| ops::left_behind(&e.path)).filter(|l| ASKED.with_borrow_mut(|a| a.insert(l.path.clone()))).collect();
    if v.is_empty() {
        return;
    }
    let d = Dialog::ask(&w.window, tr("left_title"), tr("left_note"));
    let (old, part): (Vec<_>, Vec<_>) = v.iter().partition(|l| l.was.is_some());
    for l in old.iter().take(6) {
        let n = l.was.as_ref().map_or(String::new(), |n| n.to_string_lossy().into_owned());
        d.body.append(&wrap_label(&trn("left_old", format::isolate(&n))));
    }
    if old.len() > 6 {
        d.body.append(&label(&format::ltr(&format!("+{}", old.len() - 6))));
    }
    if !part.is_empty() {
        d.body.append(&wrap_label(&trn("left_part", part.len())));
    }
    let (w2, v) = (w.clone(), Rc::new(Cell::new(v)));
    d.go(tr("left_do"), move || {
        let v = v.take();
        run(&w2, tr("work_other").into(), |_| 0, move |o, j, _| {
            let mut r = Report::default();
            for l in &v {
                match j.check().and_then(|_| o.bring_back(l)) {
                    Ok(s) => r.steps.push(s),
                    Err(e) => r.bad.push((l.path.clone(), e)),
                }
            }
            r
        }, |w, r| {
            if !r.steps.is_empty() {
                w.toast_undo(tr("left_done"));
            }
            remember(r.steps);
            complain(w, &r.bad);
        });
    });
    d.button(tr("left_later"), "", || {});
    d.window.present();
}

/// Many at once; undone together too.
pub fn rename_all(w: &Rc<Win>, v: Vec<(PathBuf, String)>) {
    let p: Vec<PathBuf> = v.iter().map(|x| x.0.clone()).collect();
    if v.is_empty() || sealed(w, &p) {
        return;
    }
    careful(w, &p, move |w| {
        let v = v.clone();
        run(w, tr("work_other").into(), |_| 0, move |o, j, _| match o.rename_all(&v, j) {
            Ok(steps) => Report { steps, ..Report::default() },
            Err(e) => Report { bad: vec![e], ..Report::default() },
        }, |w, r| {
            if !r.bad.is_empty() {
                return complain(w, &r.bad);
            }
            let mut to = vec![];
            for s in &r.steps {
                if let Step::Moved { from, to: t } = s {
                    w.follow(from, t);
                    to.push(t.clone());
                }
            }
            w.select_in(&w.dir(), to);
            w.toast_undo(&trn("done_renames", r.steps.len()));
            remember(r.steps);
        });
    });
}

/// After an action of the user's own: what it made can be taken back.
pub fn own_done(w: &Rc<Win>, name: &str, dir: &Path, r: Report) {
    let new: Vec<PathBuf> = r.steps.iter().filter_map(|s| match s { Step::Made { path } if path.parent() == Some(dir) => Some(path.clone()), _ => None }).collect();
    if !new.is_empty() {
        w.select_in(dir, new);
    }
    if r.bad.is_empty() {
        let t = trn("ow_done", format::isolate(name));
        if r.steps.is_empty() { w.toast(&t) } else { w.toast_undo(&t) }
    } else {
        complain_as(w, &trn("ow_failed", format::isolate(name)), &r.bad);
    }
    remember(r.steps);
}
/// Changes who may do what, and then goes on.
pub fn set_modes(w: &Rc<Win>, p: PathBuf, g: ops::Grant, deep: bool, then: impl Fn(&Rc<Win>) + Clone + 'static) {
    careful(w, &[p.clone()], move |w| {
        let (p, then) = (p.clone(), then.clone());
        run(w, tr("work_other").into(), |_| 0, move |o, j, _| {
            let mut steps = vec![];
            let bad = o.grant(&p, &g, deep, j, &mut steps);
            Report { steps, bad, ..Report::default() }
        }, move |w, r| {
            let fine = r.bad.is_empty();
            if fine { w.toast_undo(tr("pm_done")) } else { complain(w, &r.bad) }
            remember(r.steps);
            if fine {
                then(w);
            }
        });
    });
}

/// Puts a tag on files, or takes it off.
pub fn tag(w: &Rc<Win>, p: Vec<PathBuf>, name: &str, on: bool) {
    let o = Ops::user();
    let p: Vec<PathBuf> = p.into_iter().filter(|p| !p.parent().is_some_and(|d| o.is_trash(d) || pack::split(d).is_some())).collect();
    if p.is_empty() {
        return;
    }
    let (known, name) = (tags::known(), name.to_string());
    let label = format::isolate(&system::title(&tags::page(&name)));
    run(w, tr("work_other").into(), |_| 0, move |o, j, _| {
        let mut r = Report::default();
        for x in p {
            if j.stop.load(Ordering::Relaxed) {
                r.bad.push((x, Fault::Stopped));
                break;
            }
            match o.tag(&x, &known.change(&tags::of(&x), &name, on)) {
                Ok(s) => r.steps.extend(s),
                Err(e) => r.bad.push((x, e)),
            }
        }
        r
    }, move |w, r| {
        if !r.steps.is_empty() {
            w.toast_undo(&trn(if on { "tg_done_on" } else { "tg_done_off" }, label));
        }
        remember(r.steps);
        complain(w, &r.bad);
    });
}
/// Writes the new name of a tag on the files that have it. Those out of reach
/// keep the old one, and Klasor knows what it means.
pub fn rename_tag(w: &Rc<Win>, known: tags::Known, was: String, name: String) {
    run(w, tr("work_other").into(), |_| 0, move |o, _, _| {
        for p in known.files(std::slice::from_ref(&was), None) {
            let old = tags::of(&p);
            let new: Vec<String> = known.change(&old, &was, false).into_iter().chain(known.has(&old, &was).then(|| name.clone())).collect();
            let _ = o.tag(&p, &new);
        }
        Report::default()
    }, |_, _| {});
}

fn back(w: &Rc<Win>, redo: bool) {
    // one at a time: undoing under a running job would mix them up
    if busy() {
        return w.toast(tr("busy"));
    }
    let from = if redo { &REDO } else { &UNDO };
    let Some((s, when, what)) = from.with_borrow_mut(|u| u.pop()) else { return };
    let made: Vec<PathBuf> = s.iter().filter_map(|s| match s { Step::Made { path } => Some(path.clone()), _ => None }).collect();
    let w = w.clone();
    glib::spawn_future_local(async move {
        // what was worked on since is not taken away without a word
        let worked = crate::pool::run(move || made.into_iter().filter(|p| ops::touched(p, when)).collect::<Vec<_>>()).await.unwrap_or_default();
        if worked.is_empty() {
            return back_now(&w, s, what, redo);
        }
        let d = Dialog::ask(&w.window, tr("undo_worked"), &trn("undo_worked_note", say(&worked)));
        let s = Rc::new(RefCell::new(Some(s)));
        let (a, b, c) = (w.clone(), s.clone(), what.clone());
        d.go(tr("undo_keep"), || {});
        d.button(tr("undo_anyway"), "", move || if let Some(s) = b.take() { back_now(&a, s, c.clone(), redo) });
        d.window.connect_close_request(move |_| {
            let (s, what) = (s.clone(), what.clone());
            // after the button that closed it has had its say
            glib::idle_add_local_once(move || {
            // thought better of it: it can still be undone later
            if let Some(s) = s.take() {
                (if redo { &REDO } else { &UNDO }).with_borrow_mut(|u| u.push((s, when, what)));
            }
            });
            glib::Propagation::Proceed
        });
        d.window.present();
    });
}
fn back_now(w: &Rc<Win>, s: Vec<Step>, what: What, redo: bool) {
    let dir = w.dir();
    run(w, tr("work_other").into(), |_| 0, move |o, j, _| {
        let (steps, bad) = o.undo(&s, j);
        Report { steps, bad, ..Report::default() }
    }, move |w, r| {
        let here: Vec<_> = r.steps.iter().filter_map(|s| match s { Step::Made { path } => Some(path), Step::Moved { to, .. } => Some(to), _ => None }).filter(|p| p.parent() == Some(&dir)).cloned().collect();
        if !here.is_empty() {
            w.select_in(&dir, here);
        }
        if !r.steps.is_empty() {
            w.toast(&trn(if redo { "redone" } else { "undone" }, what.say()));
            (if redo { &UNDO } else { &REDO }).with_borrow_mut(|u| u.push((r.steps, std::time::SystemTime::now(), what)));
            w.update_actions();
        }
        or_for_good(w, r.bad);
    });
}
pub fn undo(w: &Rc<Win>) {
    back(w, false)
}
pub fn redo(w: &Rc<Win>) {
    back(w, true)
}

/// Empties the list of recent files, once the user is sure.
pub fn clear_recent(w: &Rc<Win>) {
    let d = Dialog::ask(&w.window, tr("re_ask"), tr("re_ask_note"));
    d.go(tr("re_clear"), system::clear_recent);
    d.cancel();
    d.window.present();
}

// ---- clipboard ----

pub fn put(w: &Rc<Win>, p: Vec<PathBuf>, cut: bool) {
    if sealed(w, &p) {
        return;
    }
    if p.is_empty() {
        return;
    }
    let uris: Vec<String> = p.iter().filter_map(|p| glib::filename_to_uri(p, None).ok()).map(|s| s.to_string()).collect();
    let text = format!("{}\n{}", if cut { "cut" } else { "copy" }, uris.join("\n"));
    let both = gdk::ContentProvider::new_union(&[system::file_list(&p), gdk::ContentProvider::for_bytes(MIME, &glib::Bytes::from_owned(text.into_bytes()))]);
    let _ = WidgetExt::display(&w.window).clipboard().set_content(Some(&both));
    CUT.with_borrow_mut(|c| {
        c.clear();
        if cut {
            c.extend(p);
        }
    });
    w.repaint();
    w.toast(tr(if cut { "cut_done" } else { "copied_done" }));
}
pub fn drop_cut(w: &Rc<Win>) {
    if CUT.with_borrow_mut(|c| !std::mem::take(c).is_empty()) {
        let _ = WidgetExt::display(&w.window).clipboard().set_content(gdk::ContentProvider::NONE);
        w.repaint();
    }
}
pub fn can_paste(d: &gdk::Display) -> bool {
    has_files(d) || has_picture(d)
}
fn has_files(d: &gdk::Display) -> bool {
    let f = d.clipboard().formats();
    f.contain_mime_type(MIME) || f.contain_mime_type("text/uri-list") || f.contains_type(gdk::FileList::static_type())
}
/// Is there a picture, and nothing that pasting would rather mean?
fn has_picture(d: &gdk::Display) -> bool {
    let f = d.clipboard().formats();
    PICTURES.iter().any(|p| f.contain_mime_type(p.0)) || f.contains_type(gdk::Texture::static_type())
}
/// What pasting would do now, for the menu.
pub fn paste_name(d: &gdk::Display) -> &'static str {
    tr(if !has_files(d) && has_picture(d) { "paste_pic" } else { "paste" })
}
/// Kept as they come, the best first.
const PICTURES: &[(&str, &str)] = &[("image/png", "png"), ("image/jpeg", "jpg"), ("image/webp", "webp"), ("image/gif", "gif")];
/// Makes a file of the picture on the clipboard, and asks for its name.
fn paste_picture(w: &Rc<Win>, dir: PathBuf) {
    let (w, c) = (w.clone(), WidgetExt::display(&w.window).clipboard());
    glib::spawn_future_local(async move {
        let mut got = None;
        if let Some((mime, ext)) = PICTURES.iter().find(|p| c.formats().contain_mime_type(p.0)) {
            got = read(&c, mime, 512 << 20).await.filter(|b| !b.is_empty()).map(|b| (b, *ext));
        }
        if got.is_none() {
            if let Ok(Some(t)) = c.read_texture_future().await {
                got = crate::pool::run(move || t.save_to_png_bytes().to_vec()).await.map(|b| (b, "png"));
            }
        }
        let Some((b, ext)) = got else { return w.toast(tr("pic_none")) };
        let when = glib::DateTime::now_local().and_then(|d| d.format("%Y-%m-%d %H.%M")).map(|s| s.to_string()).unwrap_or_default();
        let name = format!("{} {when}.{ext}", tr("pic_name"));
        let d = dir.clone();
        run(&w, trn("work_copy", format::isolate(&name)), |_| 0, move |o, _, _| match o.new_file(&d, &name, &b) {
            Ok(s) => Report { steps: vec![s], ..Report::default() },
            Err(e) => Report { bad: vec![(d.join(name), e)], ..Report::default() },
        }, move |w, r| {
            match r.steps.into_iter().next() {
                // whoever has moved on meanwhile is not called back
                Some(s) if w.dir() == dir => made(w, s),
                s => remember(s.into_iter().collect()),
            }
            complain(w, &r.bad);
        });
    });
}
/// All that the clipboard has of one kind; none if that is over `most`.
async fn read(c: &gdk::Clipboard, mime: &str, most: usize) -> Option<Vec<u8>> {
    let (s, _) = c.read_future(&[mime], glib::Priority::DEFAULT).await.ok()?;
    let mut all = vec![];
    loop {
        let b = s.read_bytes_future(1 << 16, glib::Priority::DEFAULT).await.ok()?;
        if b.is_empty() {
            return Some(all);
        }
        all.extend_from_slice(&b);
        if all.len() > most {
            return None;
        }
    }
}
/// Another program took over the clipboard.
pub fn clipboard_changed(w: &Rc<Win>, c: &gdk::Clipboard) {
    if !c.is_local() && CUT.with_borrow_mut(|c| !std::mem::take(c).is_empty()) {
        w.repaint();
    }
    w.update_actions();
}
pub fn paste(w: &Rc<Win>) {
    let c = WidgetExt::display(&w.window).clipboard();
    if !can_paste(&WidgetExt::display(&w.window)) {
        return;
    }
    let (w, dir) = (w.clone(), w.dir());
    if sealed(&w, &[dir.join("x")]) {
        return;
    }
    if !has_files(&WidgetExt::display(&w.window)) {
        return paste_picture(&w, dir);
    }
    glib::spawn_future_local(async move {
        let mut got: Option<(bool, Vec<PathBuf>)> = None;
        if c.formats().contain_mime_type(MIME) {
            got = read(&c, MIME, 32 << 20).await.and_then(|b| parse(&String::from_utf8_lossy(&b)));
        }
        if got.is_none() {
            if let Ok(v) = c.read_value_future(gdk::FileList::static_type(), glib::Priority::DEFAULT).await {
                got = v.get::<gdk::FileList>().ok().map(|l| (false, l.files().into_iter().filter_map(|f| f.path()).collect()));
            }
        }
        let Some((cut, p)) = got.filter(|g| !g.1.is_empty()) else { return };
        if cut {
            // pasted once: the files are no longer where the clipboard says
            CUT.with_borrow_mut(|c| c.clear());
            let _ = c.set_content(gdk::ContentProvider::NONE);
            w.repaint();
        }
        transfer(&w, p, dir, !cut);
    });
}
fn parse(s: &str) -> Option<(bool, Vec<PathBuf>)> {
    let mut l = s.trim_end_matches('\0').lines();
    let cut = match l.next()? {
        "cut" => true,
        "copy" => false,
        _ => return None,
    };
    Some((cut, l.filter_map(|u| glib::filename_from_uri(u.trim()).ok()).map(|x| x.0).collect()))
}

// ---- dropping ----

/// Copy or move: Ctrl and Shift decide; otherwise moving stays within a
/// drive and copying goes between drives.
pub fn drop_copies(t: &gtk::DropTarget, src: &[PathBuf], dir: &Path) -> bool {
    let a = t.current_drop().map_or(gdk::DragAction::COPY, |d| d.actions());
    match (a.contains(gdk::DragAction::COPY), a.contains(gdk::DragAction::MOVE)) {
        (_, false) => true,
        (false, true) => false,
        _ => !src.iter().all(|p| ops::same_drive(p, dir)),
    }
}
pub fn dragged(t: &gtk::DropTarget) -> Vec<PathBuf> {
    t.value().and_then(|v| v.get::<gdk::FileList>().ok()).map(|l| l.files().into_iter().filter_map(|f| f.path()).collect()).unwrap_or_default()
}
pub fn fits(src: &[PathBuf], dir: &Path) -> bool {
    // not onto itself, not into itself
    !src.iter().any(|p| dir.starts_with(p))
}
/// Lets files be dropped on `x`, into the folder that `dest` names.
pub fn accept(w: &Rc<Win>, x: &impl IsA<gtk::Widget>, mark: bool, dest: impl Fn() -> Option<PathBuf> + Clone + 'static) {
    if w.pick.is_some() {
        return;
    }
    let t = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY | gdk::DragAction::MOVE);
    t.set_preload(true);
    let d = dest.clone();
    t.connect_accept(move |_, drop| d().is_some() && drop.formats().contains_type(gdk::FileList::static_type()));
    let x = x.clone().upcast::<gtk::Widget>();
    let (d, y) = (dest.clone(), x.downgrade());
    t.connect_motion(move |t, _, _| {
        let Some(dir) = d() else { return gdk::DragAction::empty() };
        let src = dragged(t);
        if !fits(&src, &dir) {
            return gdk::DragAction::empty();
        }
        let copy = drop_copies(t, &src, &dir);
        if !copy && src.iter().all(|p| p.parent() == Some(&dir)) && !src.is_empty() {
            return gdk::DragAction::empty();
        }
        if let Some(y) = y.upgrade().filter(|_| mark) {
            y.add_css_class("into");
        }
        if copy { gdk::DragAction::COPY } else { gdk::DragAction::MOVE }
    });
    let y = x.downgrade();
    t.connect_leave(move |_| {
        if let Some(y) = y.upgrade() {
            y.remove_css_class("into");
        }
    });
    let (w, y) = (w.clone(), x.downgrade());
    t.connect_drop(move |t, v, _, _| {
        if let Some(y) = y.upgrade() {
            y.remove_css_class("into");
        }
        let (Some(dir), Ok(l)) = (dest(), v.get::<gdk::FileList>()) else { return false };
        let src: Vec<_> = l.files().into_iter().filter_map(|f| f.path()).collect();
        if src.is_empty() || !fits(&src, &dir) {
            return false;
        }
        let copy = drop_copies(t, &src, &dir);
        let w = w.clone();
        // after the drag has ended, so that a question can take the focus
        glib::idle_add_local_once(move || transfer(&w, src, dir, copy));
        true
    });
    x.add_controller(t);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn what_undo_is_about() {
        let p = |s: &str| PathBuf::from(s);
        let moved = |a: &str, b: &str| Step::Moved { from: p(a), to: p(b) };
        let gone = || Step::Trashed { from: p("/b/x"), file: p("/t/x") };
        let of = |s: &[Step]| { let w = What::of(s); (w.0, w.1.map(|p| p.to_string_lossy().into_owned()), w.2) };
        assert_eq!(of(&[moved("/a/x", "/a/y")]), ("u_rename", Some("/a/x".into()), 1));
        assert_eq!(of(&[moved("/a/x", "/b/x"), moved("/a/y", "/b/y")]), ("u_move", None, 2));
        // moved over another, which went to the trash
        assert_eq!(of(&[gone(), moved("/a/x", "/b/x")]), ("u_move", Some("/a/x".into()), 1));
        assert_eq!(of(&[gone()]), ("u_trash", Some("/b/x".into()), 1));
        assert_eq!(of(&[Step::Made { path: p("/a") }, moved("/a/x", "/b/x")]).0, "u_other");
        let old = glib::user_data_dir().join("Trash/files/x");
        assert_eq!(of(&[Step::Moved { from: old, to: p("/a/x") }]), ("u_restore", Some("/a/x".into()), 1));
    }
    #[test]
    fn clipboard_text() {
        let (cut, p) = parse("cut\nfile:///tmp/%D7%90.txt\nfile:///b%20c\n").unwrap();
        assert!(cut);
        assert_eq!(p, [PathBuf::from("/tmp/א.txt"), PathBuf::from("/b c")]);
        assert!(!parse("copy\nfile:///a").unwrap().0);
        assert!(parse("file:///a").is_none());
    }
    #[test]
    fn dropping_on_itself() {
        let p = |s: &str| PathBuf::from(s);
        assert!(!fits(&[p("/a/b")], &p("/a/b")));
        assert!(!fits(&[p("/a/b")], &p("/a/b/c")));
        assert!(fits(&[p("/a/b")], &p("/a/bc")));
    }
}
