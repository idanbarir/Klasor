//! Klasor as the window in which files are chosen, to open or to save.
//! It is the ordinary window with a bar at the bottom instead of the tabs.

use crate::config;
use crate::files::Entry;
use crate::i18n::{tr, trn};
use crate::ui::*;
use crate::window::Win;
use crate::{format, ops, system};
use gtk::prelude::*;
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::ffi::CString;
use std::path::PathBuf;
use std::rc::Rc;

#[derive(Clone, PartialEq, Debug)]
pub enum Kind {
    Open { many: bool, dirs: bool },
    Save,
    /// A folder in which these names will be written.
    Into(Vec<String>),
}
/// Patterns such as "*.pdf" (0) or types such as "image/png" (1).
#[derive(Clone, PartialEq, Debug)]
pub struct Filter {
    pub name: String,
    pub rules: Vec<(u32, String)>,
}
impl Filter {
    pub fn fits(&self, name: &str) -> bool {
        self.rules.iter().any(|(k, r)| match k {
            0 => glob(r, name),
            _ => gio::content_type_is_a(&system::type_of_name(name), r),
        })
    }
    /// "pdf" when the filter stands for one kind of name only.
    fn ext(&self) -> Option<&str> {
        match &self.rules[..] {
            [(0, r)] => r.strip_prefix("*.").filter(|e| !e.is_empty() && e.chars().all(|c| c.is_ascii_alphanumeric())),
            _ => None,
        }
    }
}
fn glob(rule: &str, name: &str) -> bool {
    let (Ok(r), Ok(n)) = (CString::new(rule), CString::new(name)) else { return false };
    // SAFETY: both are valid NUL-terminated strings; 16 is FNM_CASEFOLD in glibc.
    unsafe { libc::fnmatch(r.as_ptr(), n.as_ptr(), 16) == 0 }
}
/// The name as it should be once another file type is picked.
fn with_type(name: &str, all: &[Filter], now: &Filter) -> Option<String> {
    let new = now.ext()?;
    let (stem, old) = format::split_ext(name);
    let known = all.iter().filter_map(|f| f.ext()).any(|e| e.eq_ignore_ascii_case(old));
    (known && !old.eq_ignore_ascii_case(new)).then(|| format!("{stem}.{new}"))
}

/// A question the asking app wants under the list.
#[derive(Clone, PartialEq, Debug)]
pub struct Choice {
    pub id: String,
    pub label: String,
    /// None for a yes/no question.
    pub options: Vec<(String, String)>,
    pub now: String,
}
#[derive(Clone, Debug)]
pub struct Request {
    pub kind: Kind,
    pub title: String,
    pub accept: Option<String>,
    pub filters: Vec<Filter>,
    pub filter: usize,
    pub choices: Vec<Choice>,
    pub name: String,
    pub dir: Option<PathBuf>,
}
impl Request {
    pub fn new(kind: Kind, title: &str) -> Request {
        Request { kind, title: title.into(), accept: None, filters: vec![], filter: 0, choices: vec![], name: String::new(), dir: None }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    pub paths: Vec<PathBuf>,
    pub filter: usize,
    pub choices: Vec<(String, String)>,
}
type Done = Box<dyn FnOnce(Option<Answer>)>;
pub struct Pick {
    pub req: Request,
    pub bar: gtk::Box,
    name: gtk::Entry,
    ok: gtk::Button,
    filter: Cell<usize>,
    choices: RefCell<Vec<(String, String)>>,
    last: RefCell<Option<PathBuf>>,
    done: RefCell<Option<Done>>,
}
impl Pick {
    fn new(req: Request, done: Done) -> Pick {
        Pick {
            bar: css(vbox(8), "pickbar"),
            name: gtk::Entry::new(),
            ok: gtk::Button::new(),
            filter: Cell::new(req.filter),
            choices: RefCell::new(req.choices.iter().map(|c| (c.id.clone(), c.now.clone())).collect()),
            last: RefCell::default(),
            done: RefCell::new(Some(done)),
            req,
        }
    }
    pub fn shows(&self, e: &Entry) -> bool {
        e.is_dir || !matches!(self.req.kind, Kind::Open { dirs: true, .. } | Kind::Into(_)) && self.req.filters.get(self.filter.get()).is_none_or(|f| f.fits(&e.name))
    }
    pub fn wants_files(&self) -> bool {
        matches!(self.req.kind, Kind::Open { dirs: false, .. })
    }
    pub fn end(&self, a: Option<Answer>) {
        if let Some(f) = self.done.take() {
            f(a);
        }
    }
    fn answer(&self, paths: Vec<PathBuf>) -> Answer {
        Answer { paths, filter: self.filter.get(), choices: self.choices.borrow().clone() }
    }
}

/// Opens the window. `done` is called once, with None if nothing was chosen.
pub fn ask(app: &gtk::Application, req: Request, done: impl FnOnce(Option<Answer>) + 'static) -> Rc<Win> {
    let home = glib::home_dir();
    let start = [req.dir.clone(), config::get(|c| c.pick_dir.clone())].into_iter().flatten().find(|p| p.is_dir()).unwrap_or(home);
    let w = Win::picker(app, Pick::new(req, Box::new(done)), start);
    fill(&w);
    w
}
/// For Klasor's own questions.
pub fn ask_from(w: &gtk::Window, req: Request, done: impl FnOnce(Vec<PathBuf>) + 'static) {
    let app = w.application().or_else(|| w.transient_for().and_then(|w| w.application()));
    let Some(app) = app.or_else(|| gio::Application::default().and_downcast()) else { return };
    let p = ask(&app, req, |a| if let Some(a) = a { done(a.paths) });
    p.window.set_transient_for(Some(w));
    p.window.set_modal(true);
    p.window.present();
}

fn fill(w: &Rc<Win>) {
    let p = w.pick.as_ref().unwrap();
    let save = p.req.kind == Kind::Save;
    if save {
        let r = hbox(8);
        r.append(&label(tr("pick_name")));
        p.name.set_text(&p.req.name);
        describe(&p.name, tr("pick_name"));
        r.append(&field(&p.name));
        r.last_child().unwrap().set_hexpand(true);
        p.bar.append(&r);
        let w2 = Rc::downgrade(w);
        p.name.connect_activate(move |_| if let Some(w) = w2.upgrade() { accept(&w) });
        let w2 = Rc::downgrade(w);
        p.name.connect_changed(move |_| if let Some(w) = w2.upgrade() { update(&w) });
    }
    let r = css(hbox(8), "bt");
    if !p.req.filters.is_empty() {
        let names: Vec<&str> = p.req.filters.iter().map(|f| f.name.as_str()).collect();
        let d = gtk::DropDown::from_strings(&names);
        d.set_selected(p.filter.get() as u32);
        describe(&d, tr("pick_type"));
        let w2 = Rc::downgrade(w);
        d.connect_selected_notify(move |d| {
            let Some(w) = w2.upgrade() else { return };
            let p = w.pick.as_ref().unwrap();
            p.filter.set(d.selected() as usize);
            if let Some(n) = p.req.filters.get(p.filter.get()).and_then(|f| with_type(&p.name.text(), &p.req.filters, f)) {
                p.name.set_text(&n);
            }
            w.tab().show(&w);
        });
        r.append(&d);
    }
    for (i, c) in p.req.choices.iter().enumerate() {
        let w2 = Rc::downgrade(w);
        let set = move |v: &str| if let Some(w) = w2.upgrade() { w.pick.as_ref().unwrap().choices.borrow_mut()[i].1 = v.into() };
        if c.options.is_empty() {
            let b = gtk::CheckButton::with_label(&c.label);
            b.set_active(c.now == "true");
            b.connect_toggled(move |b| set(if b.is_active() { "true" } else { "false" }));
            r.append(&b);
        } else {
            r.append(&label(&c.label));
            let d = gtk::DropDown::from_strings(&c.options.iter().map(|o| o.1.as_str()).collect::<Vec<_>>());
            d.set_selected(c.options.iter().position(|o| o.0 == c.now).unwrap_or(0) as u32);
            let ids: Vec<String> = c.options.iter().map(|o| o.0.clone()).collect();
            d.connect_selected_notify(move |d| if let Some(v) = ids.get(d.selected() as usize) { set(v) });
            r.append(&d);
        }
    }
    r.append(&spacer());
    let text = p.req.accept.clone().filter(|t| !t.is_empty()).unwrap_or_else(|| tr(match p.req.kind {
        Kind::Open { dirs: false, .. } => "open",
        Kind::Open { .. } => "pick_this",
        _ => "save",
    }).into());
    // apps mark a shortcut letter with an underscore
    p.ok.set_label(&text.replace('_', ""));
    p.ok.add_css_class("go");
    let w2 = Rc::downgrade(w);
    p.ok.connect_clicked(move |_| if let Some(w) = w2.upgrade() { accept(&w) });
    r.append(&p.ok);
    let w2 = Rc::downgrade(w);
    r.append(&button("", Some(tr("cancel")), "", move || if let Some(w) = w2.upgrade() { w.window.close() }));
    p.bar.append(&r);
    update(w);
    if save {
        let n = p.name.clone();
        // once the window is there, or the file list takes the focus
        glib::timeout_add_local_once(std::time::Duration::from_millis(60), move || {
            n.grab_focus();
            n.select_region(0, format::split_ext(&n.text()).0.chars().count() as i32);
        });
    }
}

/// After the marked files or the name have changed.
pub fn update(w: &Rc<Win>) {
    let Some(p) = &w.pick else { return };
    let s = w.tab().selected();
    let ok = match &p.req.kind {
        Kind::Open { many, dirs: false } => s.len() == 1 || *many && !s.is_empty() && s.iter().all(|e| !e.is_dir),
        Kind::Open { many, .. } => s.len() < 2 || *many,
        Kind::Into(_) => true,
        Kind::Save => {
            // a file that is pointed at lends its name, once
            let now = s.first().filter(|e| s.len() == 1 && !e.is_dir);
            if *p.last.borrow() != now.map(|e| e.path.clone()) {
                p.last.replace(now.map(|e| e.path.clone()));
                if let Some(e) = now {
                    p.name.set_text(&e.name);
                }
            }
            !p.name.text().trim().is_empty()
        }
    };
    p.ok.set_sensitive(ok);
}
/// A file was double-clicked, or Enter was pressed on it.
pub fn activate(w: &Rc<Win>, e: &Entry) {
    let p = w.pick.as_ref().unwrap();
    match p.req.kind {
        Kind::Open { dirs: false, .. } => finish(w, vec![e.path.clone()]),
        Kind::Save => {
            p.name.set_text(&e.name);
            accept(w);
        }
        _ => {}
    }
}
fn finish(w: &Rc<Win>, paths: Vec<PathBuf>) {
    let p = w.pick.as_ref().unwrap();
    let dir = w.dir();
    if dir.to_str().is_some() && !system::is_recent(&dir) {
        config::set(|c| c.pick_dir = Some(dir));
    }
    p.end(Some(p.answer(paths)));
    w.window.close();
}
pub fn accept(w: &Rc<Win>) {
    let p = w.pick.as_ref().unwrap();
    if !p.ok.is_sensitive() {
        return;
    }
    let s = w.tab().selected();
    match &p.req.kind {
        Kind::Open { dirs: false, .. } => match &s[..] {
            [] => {}
            [e] if e.is_dir => w.go(&e.path),
            _ => finish(w, s.into_iter().map(|e| e.path).collect()),
        },
        Kind::Open { .. } => finish(w, if s.is_empty() { vec![w.dir()] } else { s.into_iter().map(|e| e.path).collect() }),
        Kind::Into(names) => {
            let dir = match &s[..] {
                [e] if e.is_dir => e.path.clone(),
                _ => w.dir(),
            };
            if !can_write(w, &dir) {
                return;
            }
            let mut all: Vec<PathBuf> = vec![];
            for n in names {
                let n = PathBuf::from(n);
                let Some(n) = n.file_name() else { continue };
                all.push(free(&dir, n, &all));
            }
            finish(w, all);
        }
        Kind::Save => {
            let text = p.name.text();
            let to = system::typed_path(&text, &w.dir());
            if to.is_dir() {
                p.name.set_text("");
                return w.go(&to);
            }
            let (Some(dir), Some(name)) = (to.parent(), to.file_name()) else { return };
            if !dir.is_dir() {
                return w.toast(tr("no_path"));
            }
            if !ops::valid_name(&name.to_string_lossy()) || text.trim_end().ends_with('/') {
                return w.toast(tr("bad_name"));
            }
            if !can_write(w, dir) {
                return;
            }
            if !ops::exists(&to) {
                return finish(w, vec![to]);
            }
            let d = Dialog::ask(&w.window, &trn("pick_replace", format::isolate(&name.to_string_lossy())), tr("pick_replace_note"));
            let w = w.clone();
            d.go(tr("replace"), move || finish(&w, vec![to.clone()]));
            d.cancel();
            d.window.present();
        }
    }
}
/// A free name, also among files that are still to be written.
fn free(dir: &std::path::Path, n: &std::ffi::OsStr, taken: &[PathBuf]) -> PathBuf {
    let mut p = ops::free_name(dir, n, false);
    let (stem, ext) = format::split_ext(&n.to_string_lossy()).pipe(|(s, e)| (s.to_string(), if e.is_empty() { String::new() } else { format!(".{e}") }));
    let mut k = 2;
    while taken.contains(&p) || ops::exists(&p) {
        p = dir.join(format!("{stem} ({k}){ext}"));
        k += 1;
    }
    p
}
trait Pipe: Sized {
    fn pipe<R>(self, f: impl FnOnce(Self) -> R) -> R {
        f(self)
    }
}
impl<T> Pipe for T {}
fn can_write(w: &Rc<Win>, dir: &std::path::Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    // SAFETY: a valid NUL-terminated string that outlives the call.
    let ok = CString::new(dir.as_os_str().as_bytes()).is_ok_and(|c| unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 });
    if !ok {
        w.toast(tr("pick_denied"));
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::*;
    fn f(name: &str, rules: &[(u32, &str)]) -> Filter {
        Filter { name: name.into(), rules: rules.iter().map(|r| (r.0, r.1.into())).collect() }
    }
    #[test]
    fn filters() {
        let pdf = f("PDF", &[(0, "*.pdf")]);
        assert!(pdf.fits("a.pdf") && pdf.fits("מכתב.PDF") && !pdf.fits("a.pdf.txt"));
        assert!(f("", &[(0, "*.[jJ][pP][gG]")]).fits("x.JPG"));
        assert!(f("", &[(0, "*")]).fits("anything"));
        assert!(f("", &[(1, "image/png")]).fits("a.png") && !f("", &[(1, "image/png")]).fits("a.txt"));
        assert!(f("", &[(1, "image/*")]).fits("a.jpg"));
    }
    #[test]
    fn name_follows_the_type() {
        let all = [f("Word", &[(0, "*.docx")]), f("ODF", &[(0, "*.odt")]), f("All", &[(0, "*")])];
        assert_eq!(with_type("a.docx", &all, &all[1]).as_deref(), Some("a.odt"));
        assert_eq!(with_type("a.docx", &all, &all[2]), None);
        // an ending that belongs to no type is part of the name
        assert_eq!(with_type("v1.2", &all, &all[0]), None);
    }
    #[test]
    fn many_names_stay_apart() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.txt"), "").unwrap();
        let mut all = vec![];
        for _ in 0..3 {
            all.push(free(d.path(), "a.txt".as_ref(), &all));
        }
        assert_eq!(all, ["a (2).txt", "a (3).txt", "a (4).txt"].map(|n| d.path().join(n)));
    }
}
