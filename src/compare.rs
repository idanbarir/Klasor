//! "Compare": what two folders have that the other lacks, and copying it over.

use crate::diff::{self, Facts, Found, Is, Row};
use crate::i18n::{count, tr, trn};
use crate::icons::{FileIcon, Glyph};
use crate::ui::{button, css, describe, hbox, item, menu, name_label, on_click, sep, vbox, wrap_label};
use crate::window::Win;
use crate::{config, format, system, work};
use gtk::prelude::*;
use gtk::{gdk, gio, glib, pango};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// A line of the list: a heading, or a row by its number.
#[derive(Clone, Copy, PartialEq)]
enum Line {
    Head(Is),
    Row(usize),
}
struct Compare {
    w: Rc<Win>,
    window: gtk::Window,
    dirs: [PathBuf; 2],
    names: [String; 2],
    stack: gtk::Stack,
    wait: gtk::Label,
    none: gtk::Label,
    store: gio::ListStore,
    sum: gtk::Label,
    /// Copies to the first folder, and to the second.
    to: [gtk::Button; 2],
    jobs: gtk::Box,
    found: RefCell<Found>,
    /// Rows the user does not want copied, and unclear ones they do.
    off: RefCell<HashSet<PathBuf>>,
    on: RefCell<HashSet<PathBuf>>,
    boxes: RefCell<Vec<(glib::WeakRef<gtk::ListItem>, glib::WeakRef<gtk::CheckButton>)>>,
    quiet: Cell<bool>,
    stop: RefCell<Arc<AtomicBool>>,
}
thread_local!(static OPEN: RefCell<Vec<Weak<Compare>>> = RefCell::default());

/// Files were changed somewhere in the app.
pub fn changed() {
    let all: Vec<Rc<Compare>> = OPEN.with_borrow_mut(|v| {
        v.retain(|s| s.strong_count() > 0);
        v.iter().filter_map(|s| s.upgrade()).collect()
    });
    all.iter().filter(|c| c.window.is_visible()).for_each(|c| c.start());
}
/// Which way a difference is copied: to the first folder, to the second, or
/// either, when only the user can tell.
fn goes(is: Is, to: usize) -> bool {
    match is {
        Is::OnlyLeft | Is::NewLeft => to == 1,
        Is::OnlyRight | Is::NewRight => to == 0,
        Is::Differ | Is::Unread => true,
    }
}
/// Two names that can be told apart.
fn names(a: &Path, b: &Path) -> [String; 2] {
    let up = |p: &Path| p.parent().map(system::title).unwrap_or_default();
    let (x, y) = (system::title(a), system::title(b));
    if x != y {
        return [x, y];
    }
    if up(a) != up(b) {
        return [format!("{x} ({})", up(a)), format!("{y} ({})", up(b))];
    }
    [a, b].map(|p| format::ltr(&p.to_string_lossy()))
}

pub fn open(w: &Rc<Win>, a: &Path, b: &Path) {
    if a == b {
        return w.toast(tr("same_side"));
    }
    if [a, b].iter().any(|p| system::is_recent(p) || crate::pack::split(p).is_some() || crate::ops::Ops::user().is_trash(p)) {
        return w.toast(tr("cmp_folders"));
    }
    let window = css(gtk::Window::new(), "klasor");
    window.set_transient_for(Some(&w.window));
    window.set_destroy_with_parent(true);
    window.set_default_size(w.window.width().clamp(760, 1040), w.window.height().clamp(520, 760));
    window.set_direction(w.window.direction());
    window.set_title(Some(tr("cmp")));
    let h = gtk::HeaderBar::new();
    h.set_title_widget(Some(&css(name_label(tr("cmp")), "title")));
    window.set_titlebar(Some(&h));

    let me: Rc<RefCell<Weak<Compare>>> = Rc::default();
    let act = |f: Box<dyn Fn(&Rc<Compare>)>| {
        let me = me.clone();
        move || if let Some(s) = me.borrow().upgrade() { f(&s) }
    };
    let names = names(a, b);
    let nav = css(hbox(8), "nav");
    for (i, p) in [a, b].into_iter().enumerate() {
        if i == 1 {
            nav.append(&css(Glyph::new("swap"), "dim"));
        }
        let v = css(vbox(0), "field cmpside");
        v.set_hexpand(true);
        v.append(&css(name_label(&names[i]), "bold"));
        let l = css(name_label(&format::ltr(&p.to_string_lossy())), "dim small");
        l.set_ellipsize(pango::EllipsizeMode::Middle);
        v.append(&l);
        nav.append(&v);
    }
    nav.append(&button("refresh", None, &format!("{} (F5)", tr("cmp_again")), act(Box::new(|s| s.start()))));

    let store = gio::ListStore::new::<glib::BoxedAnyObject>();
    let list = css(gtk::ListView::new(Some(gtk::NoSelection::new(Some(store.clone()))), Some(rows(&me))), "cmp");
    list.set_single_click_activate(true);
    describe(&list, tr("cmp"));
    let go = me.clone();
    list.connect_activate(move |_, i| if let Some(s) = go.borrow().upgrade() { s.toggle(i) });
    let sc = gtk::ScrolledWindow::new();
    sc.set_hscrollbar_policy(gtk::PolicyType::Never);
    sc.set_child(Some(&list));

    let wait = gtk::Label::new(None);
    let spin = gtk::Spinner::new();
    spin.set_size_request(36, 36);
    spin.start();
    let busy = vbox(16);
    busy.set_valign(gtk::Align::Center);
    busy.append(&spin);
    busy.append(&wait);
    let none = css(gtk::Label::new(None), "title");
    let stack = gtk::Stack::new();
    stack.set_vexpand(true);
    stack.add_named(&busy, Some("busy"));
    stack.add_named(&sc, Some("list"));
    stack.add_named(&none, Some("none"));

    let sum = css(wrap_label(""), "dim small");
    sum.set_hexpand(true);
    let to = [0, 1].map(|i| css(button("", Some(""), "", act(Box::new(move |s| s.copy(i)))), "go"));
    let foot = css(hbox(8), "cmpfoot bt");
    foot.append(&sum);
    // each stands on the side of the folder it fills
    to.iter().for_each(|b| foot.append(b));
    let jobs = css(vbox(6), "cmpjobs");
    jobs.set_visible(false);
    let all = vbox(0);
    all.append(&nav);
    all.append(&stack);
    all.append(&sep("hline"));
    all.append(&jobs);
    all.append(&foot);
    window.set_child(Some(&all));

    let s = Rc::new(Compare {
        w: w.clone(),
        window: window.clone(),
        dirs: [a.into(), b.into()],
        names,
        stack,
        wait,
        none,
        store,
        sum,
        to,
        jobs,
        found: RefCell::default(),
        off: RefCell::default(),
        on: RefCell::default(),
        boxes: RefCell::default(),
        quiet: Cell::new(false),
        stop: RefCell::default(),
    });
    me.replace(Rc::downgrade(&s));
    OPEN.with_borrow_mut(|v| v.push(Rc::downgrade(&s)));
    // the window's handlers keep `s` alive for as long as it is open
    let k = gtk::EventControllerKey::new();
    k.set_propagation_phase(gtk::PropagationPhase::Capture);
    let s2 = s.clone();
    k.connect_key_pressed(move |_, key, code, m| {
        let ctrl = m.contains(gdk::ModifierType::CONTROL_MASK);
        match key {
            gdk::Key::Escape => s2.window.close(),
            gdk::Key::F5 => s2.start(),
            _ if ctrl => match crate::keys::letter(key, code) {
                Some('z') => work::undo(&s2.w),
                Some('w') => s2.window.close(),
                _ => return glib::Propagation::Proceed,
            },
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    });
    window.add_controller(k);
    let s2 = s.clone();
    window.connect_close_request(move |_| {
        s2.stop.borrow().store(true, Ordering::Relaxed);
        glib::Propagation::Proceed
    });
    s.start();
    window.present();
}

/// Lines with a check box. A heading marks all that is under it.
fn rows(me: &Rc<RefCell<Weak<Compare>>>) -> gtk::SignalListItemFactory {
    let f = gtk::SignalListItemFactory::new();
    let m = me.clone();
    f.connect_setup(move |_, o| {
        let o = o.downcast_ref::<gtk::ListItem>().unwrap();
        let h = hbox(10);
        let c = gtk::CheckButton::new();
        // the line itself takes the clicks and the keys
        c.set_can_target(false);
        c.set_focusable(false);
        h.append(&c);
        h.append(&FileIcon::new(24));
        let v = vbox(0);
        v.set_hexpand(true);
        v.set_valign(gtk::Align::Center);
        let n = name_label("");
        n.set_ellipsize(pango::EllipsizeMode::Middle);
        v.append(&n);
        v.append(&css(name_label(""), "dim small"));
        h.append(&v);
        // date and size of the one, then of the other
        for width in [140, 80, 140, 80] {
            let l = name_label("");
            l.set_size_request(width, -1);
            l.set_halign(gtk::Align::Fill);
            h.append(&l);
        }
        let (o2, me) = (o.downgrade(), m.clone());
        on_click(&h, 3, move |g, _, x, y| {
            let (Some(s), Some(i)) = (me.borrow().upgrade(), o2.upgrade().map(|o| o.position())) else { return };
            s.menu(&g.widget().unwrap(), x, y, i);
        });
        if let Some(s) = m.borrow().upgrade() {
            s.boxes.borrow_mut().push((o.downgrade(), c.downgrade()));
        }
        o.set_child(Some(&h));
    });
    let m = me.clone();
    f.connect_bind(move |_, o| {
        let o = o.downcast_ref::<gtk::ListItem>().unwrap();
        let Some(s) = m.borrow().upgrade() else { return };
        let Some(line) = s.line(o.position()) else { return };
        let kids: Vec<gtk::Widget> = std::iter::successors(o.child().and_then(|h| h.first_child()), |c| c.next_sibling()).collect();
        let c = kids[0].downcast_ref::<gtk::CheckButton>().unwrap();
        let icon = kids[1].downcast_ref::<FileIcon>().unwrap();
        let name = kids[2].first_child().and_downcast::<gtk::Label>().unwrap();
        let sub = kids[2].last_child().and_downcast::<gtk::Label>().unwrap();
        let sides = [3, 4, 5, 6].map(|i| kids[i].downcast_ref::<gtk::Label>().unwrap());
        let found = s.found.borrow();
        icon.set_visible(matches!(line, Line::Row(_)));
        sides.iter().for_each(|l| l.set_visible(matches!(line, Line::Row(_))));
        match line {
            Line::Head(is) => {
                name.add_css_class("bold");
                name.set_text(&s.heading(is));
                let n = found.rows.iter().filter(|r| r.is == is).count();
                sub.set_text(&count("item1", "items", n));
                sub.set_visible(true);
            }
            Line::Row(i) => {
                let r = &found.rows[i];
                let file = r.rel.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
                let one = r.left.or(r.right);
                let dir = one.is_some_and(|f| f.dir);
                name.remove_css_class("bold");
                name.set_text(&format::name(&file, dir, config::get(|c| c.ext)));
                if dir { icon.set_dir() } else { icon.set_file(&format::ext(&file), None) }
                let up = r.rel.parent().filter(|p| !p.as_os_str().is_empty());
                sub.set_visible(up.is_some());
                sub.set_text(&up.map_or(String::new(), |p| p.to_string_lossy().into_owned()));
                o.set_accessible_label(&file);
                let style = config::get(|c| c.date.clone());
                let say = |f: Facts| [format::date(f.mtime, &style, true), format::size(f.size)];
                for (l, (f, newer)) in sides.chunks(2).zip([(r.left, r.is == Is::NewLeft), (r.right, r.is == Is::NewRight)]) {
                    for (l, t) in l.iter().zip(f.map_or_else(|| ["—".into(), String::new()], say)) {
                        l.set_text(&t);
                        // the newer one stands out
                        if newer { l.remove_css_class("dim") } else { l.add_css_class("dim") }
                    }
                }
            }
        }
        drop(found);
        s.tick(c, line);
    });
    f
}

impl Compare {
    fn line(&self, i: u32) -> Option<Line> {
        self.store.item(i).and_downcast::<glib::BoxedAnyObject>().map(|o| *o.borrow::<Line>())
    }
    fn heading(&self, is: Is) -> String {
        let n = |i: usize| format::isolate(&self.names[i]);
        match is {
            Is::OnlyLeft => trn("cmp_only", n(0)),
            Is::OnlyRight => trn("cmp_only", n(1)),
            Is::NewLeft => trn("cmp_new", n(0)),
            Is::NewRight => trn("cmp_new", n(1)),
            Is::Differ => tr("cmp_differ").into(),
            Is::Unread => tr("cmp_unread").into(),
        }
    }
    /// Is this row to be copied? What is unclear is not, unless asked for.
    fn marked(&self, r: &Row) -> bool {
        if matches!(r.is, Is::Differ | Is::Unread) { self.on.borrow().contains(&r.rel) } else { !self.off.borrow().contains(&r.rel) }
    }
    fn mark(&self, r: &Row, yes: bool) {
        let unclear = matches!(r.is, Is::Differ | Is::Unread);
        let mut set = if unclear { self.on.borrow_mut() } else { self.off.borrow_mut() };
        if yes == unclear { set.insert(r.rel.clone()); } else { set.remove(&r.rel); }
    }
    fn tick(&self, c: &gtk::CheckButton, line: Line) {
        let found = self.found.borrow();
        let (yes, some) = match line {
            Line::Row(i) => (found.rows.get(i).is_some_and(|r| self.marked(r)), false),
            Line::Head(is) => {
                let (mut all, mut any) = (true, false);
                found.rows.iter().filter(|r| r.is == is).for_each(|r| if self.marked(r) { any = true } else { all = false });
                (all, any && !all)
            }
        };
        c.set_active(yes);
        c.set_inconsistent(some);
    }
    /// A click on a line.
    fn toggle(&self, i: u32) {
        if self.quiet.get() {
            return;
        }
        {
            let found = self.found.borrow();
            match self.line(i) {
                Some(Line::Row(i)) => if let Some(r) = found.rows.get(i) { self.mark(r, !self.marked(r)) },
                Some(Line::Head(is)) => {
                    let all = found.rows.iter().filter(|r| r.is == is).all(|r| self.marked(r));
                    found.rows.iter().filter(|r| r.is == is).for_each(|r| self.mark(r, !all));
                }
                None => return,
            }
        }
        self.boxes.borrow_mut().retain(|(o, c)| {
            let (Some(o), Some(c)) = (o.upgrade(), c.upgrade()) else { return false };
            if let Some(l) = o.item().and_then(|_| self.line(o.position())) {
                self.tick(&c, l);
            }
            true
        });
        self.tell();
    }
    fn menu(self: &Rc<Self>, at: &gtk::Widget, x: f64, y: f64, i: u32) {
        let Some(Line::Row(i)) = self.line(i) else { return };
        let Some(r) = self.found.borrow().rows.get(i).cloned() else { return };
        let mut v = vec![];
        for (k, _) in [r.left, r.right].iter().enumerate().filter(|x| x.1.is_some()) {
            let (s, p) = (self.clone(), self.dirs[k].join(&r.rel));
            v.push(item("l/folder-search", trn("cmp_show", format::isolate(&self.names[k])), "", move || {
                s.w.show_files(vec![p.clone()]);
                s.w.window.present();
            }));
        }
        menu(at, x, y, v);
    }

    fn start(self: &Rc<Self>) {
        self.stop.borrow().store(true, Ordering::Relaxed);
        let (stop, seen) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicUsize::new(0)));
        self.stop.replace(stop.clone());
        self.quiet.set(true);
        self.to.iter().for_each(|b| b.set_sensitive(false));
        // what is there stays until it takes long
        let first = self.found.borrow().rows.is_empty();
        if first {
            self.stack.set_visible_child_name("busy");
        }
        let (tx, rx) = async_channel::bounded(1);
        let ([a, b], hidden, s2, n2) = (self.dirs.clone(), config::get(|c| c.hidden), stop.clone(), seen.clone());
        std::thread::spawn(move || tx.send_blocking(diff::compare(&a, &b, hidden, &s2, &n2)));
        let (me, my) = (Rc::downgrade(self), stop.clone());
        let done = Rc::new(Cell::new(false));
        let d = done.clone();
        glib::timeout_add_local(Duration::from_millis(300), move || {
            let Some(s) = me.upgrade().filter(|_| !my.load(Ordering::Relaxed) && !d.get()) else { return glib::ControlFlow::Break };
            s.wait.set_text(&trn("cmp_wait", format::group(seen.load(Ordering::Relaxed))));
            s.stack.set_visible_child_name("busy");
            glib::ControlFlow::Continue
        });
        let me = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let r = rx.recv().await.ok().flatten();
            done.set(true);
            let Some(s) = me.upgrade().filter(|_| !stop.load(Ordering::Relaxed)) else { return };
            s.quiet.set(false);
            s.show(r);
        });
    }
    fn show(&self, r: Option<Found>) {
        let bad = r.is_none();
        let f = r.unwrap_or_default();
        let mut l: Vec<Line> = vec![];
        for (i, r) in f.rows.iter().enumerate() {
            if i == 0 || f.rows[i - 1].is != r.is {
                l.push(Line::Head(r.is));
            }
            l.push(Line::Row(i));
        }
        self.none.set_text(tr(if bad { "cmp_bad" } else { "cmp_none" }));
        self.stack.set_visible_child_name(if l.is_empty() { "none" } else { "list" });
        self.store.remove_all();
        self.found.replace(f);
        self.store.extend_from_slice(&l.into_iter().map(glib::BoxedAnyObject::new).collect::<Vec<_>>());
        self.tell();
    }
    /// The rows that a button would copy.
    fn chosen(&self, to: usize) -> Vec<Row> {
        self.found.borrow().rows.iter().filter(|r| goes(r.is, to) && self.marked(r)).cloned().collect()
    }
    /// The buttons and the line beside them.
    fn tell(&self) {
        for (i, b) in self.to.iter().enumerate() {
            let n = self.chosen(i).len();
            let l = b.child().and_then(|h| h.first_child()).and_downcast::<gtk::Label>().unwrap();
            l.set_ellipsize(pango::EllipsizeMode::Middle);
            l.set_max_width_chars(34);
            l.set_text(&format!("{} ({})", trn("cmp_to", format::isolate(&self.names[i])), format::group(n)));
            b.set_sensitive(n > 0);
        }
        let f = self.found.borrow();
        let mut t = vec![count("cmp_same1", "cmp_same", f.same)];
        if !f.shut.is_empty() {
            t.push(count("cmp_shut1", "cmp_shut", f.shut.len()));
        }
        if [0, 1].iter().any(|i| self.chosen(*i).iter().any(|r| r.left.is_some() && r.right.is_some())) {
            t.push(tr("cmp_old").into());
        }
        self.sum.set_text(&t.join(" "));
    }
    fn copy(&self, to: usize) {
        let v = self.chosen(to).into_iter().map(|r| {
            let into = self.dirs[to].join(&r.rel).parent().map(|p| p.to_path_buf()).unwrap_or_default();
            work::Bring { from: self.dirs[1 - to].join(&r.rel), into, replace: r.left.is_some() && r.right.is_some() }
        }).collect();
        work::bring(&self.w, &self.jobs, v, &self.names[to]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_newer_file_is_never_replaced_by_an_older() {
        assert!(goes(Is::NewLeft, 1) && !goes(Is::NewLeft, 0));
        assert!(goes(Is::NewRight, 0) && !goes(Is::NewRight, 1));
        assert!(goes(Is::OnlyLeft, 1) && !goes(Is::OnlyLeft, 0));
    }
    #[test]
    fn names_can_be_told_apart() {
        let n = |a: &str, b: &str| names(Path::new(a), Path::new(b));
        assert_eq!(n("/q/a", "/q/b"), ["a", "b"]);
        assert_eq!(n("/q/a", "/z/a"), ["a (q)", "a (z)"]);
        assert_ne!(n("/1/q/a", "/2/q/a")[0], n("/1/q/a", "/2/q/a")[1]);
    }
}
