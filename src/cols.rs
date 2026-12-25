//! The view in columns: the folders above the open one stand beside it, and
//! what is in the marked folder follows. The open folder itself is the usual
//! list of its tab; the columns around it only lead to other places.

use crate::config;
use crate::files::{self, Entry, Loaded, Stop};
use crate::i18n::{rtl, tr};
use crate::icons::{FileIcon, Glyph};
use crate::tab::{drop_tasks, entry, icon_px, renew, scaled, view_of, State, Tab, Tasks};
use crate::ui::*;
use crate::window::Win;
use crate::{format, system, work};
use gtk::prelude::*;
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

const WIDTH: i32 = 250;

/// What was read of a folder, and how far down it was scrolled.
#[derive(Clone)]
pub struct Known {
    pub dir: PathBuf,
    pub all: Vec<Entry>,
    pub y: f64,
}

/// A column beside the open folder.
struct Col {
    dir: PathBuf,
    /// The list, and the grip after it.
    slot: gtk::Box,
    scroll: gtk::ScrolledWindow,
    list: gtk::ListView,
    note: gtk::Label,
    store: gio::ListStore,
    sel: gtk::SingleSelection,
    all: RefCell<Vec<Entry>>,
    /// The folder in it that the way leads through.
    child: RefCell<Option<PathBuf>>,
    icons: RefCell<Vec<glib::WeakRef<FileIcon>>>,
    stop: RefCell<Stop>,
    monitor: RefCell<Option<gio::FileMonitor>>,
    again: Cell<bool>,
    win: Weak<Win>,
}
impl Drop for Col {
    fn drop(&mut self) {
        self.stop.borrow().store(true, Ordering::Relaxed);
    }
}

pub struct Strip {
    pub outer: gtk::ScrolledWindow,
    row: gtk::Box,
    /// Holds the list of the tab, with its grip.
    slot: gtk::Box,
    grip: gtk::Box,
    trail: RefCell<Vec<Rc<Col>>>,
    next: RefCell<Option<Rc<Col>>>,
    /// Search results have the room for themselves.
    alone: Cell<bool>,
    percent: Cell<i32>,
    turn: Cell<u32>,
    tab: Weak<Tab>,
    win: Weak<Win>,
}

thread_local!(static CLICK: RefCell<Option<(PathBuf, i64)>> = const { RefCell::new(None) });
/// Was this file clicked a moment ago, when it was still in a column beside?
/// Then this click makes it a double one.
pub fn second_click(p: &Path) -> bool {
    let most = gtk::Settings::default().map_or(400, |s| s.gtk_double_click_time()) as i64;
    CLICK.take().is_some_and(|(q, at)| q == p && glib::monotonic_time() / 1000 - at <= most)
}

fn width() -> i32 {
    config::get(|c| c.widths.get("columns").copied()).unwrap_or(WIDTH).clamp(120, 700)
}
/// Scrolls there as soon as the list is long enough.
pub fn scroll_later(s: &gtk::ScrolledWindow, y: f64) {
    if y <= 0. {
        return;
    }
    let a = s.vadjustment();
    let id: Rc<RefCell<Option<glib::SignalHandlerId>>> = Rc::default();
    let i = id.clone();
    let h = a.connect_changed(move |a| {
        if a.upper() - a.page_size() >= y - 1. {
            if let Some(h) = i.take() {
                a.disconnect(h);
                let a = a.clone();
                glib::idle_add_local_once(move || a.set_value(y));
            }
        }
    });
    id.replace(Some(h));
    glib::timeout_add_local_once(Duration::from_millis(500), move || if let Some(h) = id.take() { a.disconnect(h) });
}

impl Strip {
    pub fn new(t: &Rc<Tab>, w: &Rc<Win>) -> Rc<Strip> {
        let outer = css(gtk::ScrolledWindow::new(), "colstrip");
        outer.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Never);
        outer.set_vexpand(true);
        outer.set_hexpand(true);
        let row = hbox(0);
        outer.set_child(Some(&row));
        let slot = hbox(0);
        row.append(&slot);
        // the end of the way stays in sight
        outer.hadjustment().connect_changed(|a| {
            let a = a.clone();
            glib::idle_add_local_once(move || a.set_value(if rtl() { 0. } else { a.upper() - a.page_size() }));
        });
        let s = Rc::new_cyclic(|me: &Weak<Strip>| Strip {
            grip: grip(me, &row),
            outer,
            row,
            slot,
            trail: RefCell::default(),
            next: RefCell::default(),
            alone: Cell::new(false),
            percent: Cell::new(100),
            turn: Cell::new(0),
            tab: Rc::downgrade(t),
            win: Rc::downgrade(w),
        });
        s
    }
    pub fn take_in(&self, list: &gtk::Overlay) {
        self.slot.append(list);
        self.slot.append(&self.grip);
    }
    pub fn let_go(&self, list: &gtk::Overlay) {
        self.slot.remove(list);
    }
    pub fn alone(&self) -> bool {
        self.alone.get()
    }
    fn cols(&self) -> Vec<Rc<Col>> {
        self.trail.borrow().iter().chain(self.next.borrow().iter()).cloned().collect()
    }
    /// What a column has read of this folder.
    pub fn known(&self, dir: &Path) -> Option<Known> {
        self.cols().into_iter().find(|c| c.dir == dir && !c.all.borrow().is_empty()).map(|c| Known { dir: dir.into(), all: c.all.borrow().clone(), y: c.scroll.vadjustment().value() })
    }
    /// Puts the right columns around the open folder. `was` is what its list
    /// showed until now, `next` a folder that is about to be marked in it.
    pub fn sync(self: &Rc<Self>, was: Option<Known>, next: Option<&Path>) {
        let Some(t) = self.tab.upgrade() else { return };
        let dir = t.dir();
        let mut chain = Win::chain(&dir);
        chain.pop();
        let known = |d: &Path| was.clone().filter(|k| k.dir == d).or_else(|| self.known(d));
        let old = self.trail.take();
        let ways: Vec<(PathBuf, Option<PathBuf>)> = chain.iter().enumerate().map(|(i, d)| (d.clone(), Some(chain.get(i + 1).unwrap_or(&dir).clone()))).collect();
        let new: Vec<Rc<Col>> = ways.into_iter().map(|(d, child)| match old.iter().find(|c| c.dir == d) {
            Some(c) => {
                c.lead(child);
                c.clone()
            }
            None => Col::new(self, &d, known(&d), child),
        }).collect();
        let after = next.map(|d| Col::new(self, d, known(d), None));
        old.iter().filter(|c| !new.iter().any(|n| Rc::ptr_eq(n, c))).for_each(|c| self.row.remove(&c.slot));
        let mut last: Option<gtk::Box> = None;
        for c in &new {
            if c.slot.parent().is_none() { self.row.insert_child_after(&c.slot, last.as_ref()) } else { self.row.reorder_child_after(&c.slot, last.as_ref()) }
            last = Some(c.slot.clone());
        }
        self.trail.replace(new);
        self.put_next(after);
        self.fit();
    }
    fn put_next(&self, c: Option<Rc<Col>>) {
        if let Some(c) = &c {
            self.row.append(&c.slot);
        }
        if let Some(o) = self.next.replace(c) {
            self.row.remove(&o.slot);
        }
    }
    /// Search results and lists stand alone; the columns wait for the folder.
    pub fn set_alone(&self, on: bool) {
        self.alone.set(on);
        self.fit();
    }
    /// The widths, and what is seen.
    pub fn fit(&self) {
        let Some(t) = self.tab.upgrade() else { return };
        let (on, w) = (self.alone.get(), scaled(width() as f64, self.percent.get()));
        self.grip.set_visible(!on);
        self.slot.set_hexpand(on);
        t.root.set_size_request(if on { -1 } else { w }, -1);
        for c in self.cols() {
            c.slot.set_visible(!on);
            c.scroll.set_size_request(w, -1);
        }
    }
    /// Shows what is in the marked folder, once the marking rests on it.
    pub fn follow(self: &Rc<Self>) {
        self.turn.set(self.turn.get().wrapping_add(1));
        let (s, my) = (Rc::downgrade(self), self.turn.get());
        glib::timeout_add_local_once(Duration::from_millis(90), move || {
            let Some((s, t)) = s.upgrade().filter(|s| s.turn.get() == my).and_then(|s| s.tab.upgrade().map(|t| (s, t))) else { return };
            // nothing can be marked before it is read
            if s.alone.get() || t.len() == 0 && t.state.get() == State::Loading {
                return;
            }
            let want = match &t.selected()[..] {
                [e] if e.is_dir && !e.vault => Some(e.path.clone()),
                _ => None,
            };
            if s.next.borrow().as_ref().map(|c| &c.dir) == want.as_ref() {
                return;
            }
            s.put_next(want.map(|d| Col::new(&s, &d, None, None)));
            s.fit();
        });
    }
    /// Reads the columns again.
    pub fn load(&self) {
        self.cols().iter().for_each(|c| c.load());
    }
    pub fn scale(&self, percent: i32, px: i32) {
        let old = self.percent.replace(percent);
        for c in self.cols() {
            c.scroll.remove_css_class(&format!("t{old}"));
            c.scroll.add_css_class(&format!("t{percent}"));
            c.icons.borrow().iter().filter_map(|i| i.upgrade()).for_each(|i| i.set_size(px));
        }
        self.fit();
    }
    pub fn redraw(&self) {
        self.cols().iter().for_each(|c| c.icons.borrow().iter().filter_map(|i| i.upgrade()).for_each(|i| i.queue_draw()));
    }
    /// Shows again what was read, after a setting changed.
    pub fn show(&self) {
        self.cols().iter().for_each(|c| c.show());
    }
}

/// Between two columns. All have one width, so the pointer is at that many
/// times the width.
fn grip(s: &Weak<Strip>, row: &gtk::Box) -> gtk::Box {
    let g = css(hbox(0), "colgrip");
    g.set_cursor_from_name(Some("col-resize"));
    let d = gtk::GestureDrag::new();
    let (row, me) = (row.downgrade(), s.clone());
    d.connect_drag_update(move |d, dx, _| {
        let (Some((x, _)), Some(g), Some(row), Some(s)) = (d.start_point(), d.widget(), row.upgrade(), me.upgrade()) else { return };
        let Some(slot) = g.parent() else { return };
        g.add_css_class("on");
        let Some(p) = g.compute_point(&row, &gtk::graphene::Point::new((x + dx) as f32, 0.)) else { return };
        let x = if rtl() { row.width() as f32 - p.x() } else { p.x() };
        let mut n = 1;
        let mut at = slot.prev_sibling();
        while let Some(a) = at {
            n += 1;
            at = a.prev_sibling();
        }
        let w = (x as f64 / n as f64) * 100. / s.percent.get() as f64;
        config::with(|c| { c.widths.insert("columns".into(), (w.round() as i32).clamp(120, 700)); });
        s.fit();
    });
    d.connect_drag_end(|d, dx, _| {
        if let Some(g) = d.widget() {
            g.remove_css_class("on");
        }
        if dx != 0. {
            let now = width();
            config::set(|c| { c.widths.insert("columns".into(), now); });
        }
    });
    g.add_controller(d);
    let s = s.clone();
    on_click(&g, 1, move |_, n, _, _| {
        if n == 2 {
            config::set(|c| { c.widths.remove("columns"); });
            if let Some(s) = s.upgrade() {
                s.fit();
            }
        }
    });
    g
}

impl Col {
    fn new(s: &Rc<Strip>, dir: &Path, known: Option<Known>, child: Option<PathBuf>) -> Rc<Col> {
        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let sel = gtk::SingleSelection::new(None::<gio::ListStore>);
        sel.set_autoselect(false);
        sel.set_can_unselect(true);
        sel.set_model(Some(&store));
        let scroll = css(css(gtk::ScrolledWindow::new(), "files"), &format!("t{}", s.percent.get()));
        scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        let c = Rc::new_cyclic(|me: &Weak<Col>| {
            let list = css(css(gtk::ListView::new(Some(sel.clone()), Some(factory(me, &s.tab, &s.win))), "rows"), "beside");
            // the keyboard stays in the open folder
            list.set_can_focus(false);
            describe(&list, &system::title(dir));
            scroll.set_child(Some(&list));
            let note = css(wrap_label(""), "dim");
            note.set_can_target(false);
            note.set_halign(gtk::Align::Center);
            note.set_valign(gtk::Align::Start);
            note.set_margin_top(24);
            let over = gtk::Overlay::new();
            over.set_child(Some(&scroll));
            over.add_overlay(&note);
            let slot = hbox(0);
            slot.append(&over);
            slot.append(&grip(&Rc::downgrade(s), &s.row));
            slot.set_hexpand(false);
            Col { dir: dir.into(), slot, scroll, list, note, store, sel, all: RefCell::default(), child: RefCell::new(child), icons: RefCell::default(), stop: RefCell::default(), monitor: RefCell::default(), again: Cell::new(false), win: s.win.clone() }
        });
        let (d, w) = (c.dir.clone(), s.win.clone());
        let g = gtk::GestureClick::new();
        g.set_button(0);
        g.connect_pressed(move |g, _, x, y| {
            let (Some(w), d, b) = (w.upgrade(), d.clone(), g.current_button()) else { return };
            match b {
                1 => { glib::idle_add_local_once(move || w.go_on(&d)); }
                3 => w.crumb_menu(&g.widget().unwrap(), x, y, &d),
                _ => {}
            }
        });
        c.scroll.add_controller(g);
        if let Some(w) = s.win.upgrade() {
            let d = c.dir.clone();
            work::accept(&w, &c.scroll, false, move || Some(d.clone()));
        }
        let m = gio::File::for_path(dir).monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE).ok();
        if let Some(m) = &m {
            let c = Rc::downgrade(&c);
            m.connect_changed(move |_, _, _, _| {
                let Some(x) = c.upgrade().filter(|x| !x.again.replace(true)) else { return };
                let x = Rc::downgrade(&x);
                glib::timeout_add_local_once(Duration::from_millis(350), move || if let Some(x) = x.upgrade() {
                    x.again.set(false);
                    x.load();
                });
            });
        }
        c.monitor.replace(m);
        if let Some(k) = known {
            c.all.replace(k.all);
            c.show();
            scroll_later(&c.scroll, k.y);
        }
        c.load();
        c
    }
    /// Another folder in it leads on.
    fn lead(&self, child: Option<PathBuf>) {
        self.child.replace(child);
        self.mark();
    }
    fn mark(&self) {
        let at = self.child.borrow().as_ref().and_then(|p| (0..self.store.n_items()).find(|i| entry(&self.store.item(*i).unwrap()).path == *p));
        self.sel.set_selected(at.unwrap_or(gtk::INVALID_LIST_POSITION));
    }
    fn load(self: &Rc<Self>) {
        let stop: Stop = Arc::new(AtomicBool::new(false));
        self.stop.replace(stop.clone()).store(true, Ordering::Relaxed);
        let (tx, rx) = async_channel::unbounded();
        let (d, my) = (self.dir.clone(), stop.clone());
        std::thread::spawn(move || files::load(&d, &stop, |l| { let _ = tx.send_blocking(l); }));
        let c = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Ok(l) = rx.recv().await {
                let Some(c) = c.upgrade().filter(|_| !my.load(Ordering::Relaxed)) else { return };
                let (v, t) = match l {
                    Loaded::Names(v) | Loaded::Full(v) => (v, "empty"),
                    Loaded::Denied => (vec![], "denied"),
                    Loaded::Gone => (vec![], "gone"),
                    Loaded::Broken => (vec![], "f_archive"),
                };
                let first = c.store.n_items() == 0;
                c.all.replace(v);
                c.show();
                c.note.set_text(if c.store.n_items() == 0 { tr(t) } else { "" });
                let i = c.sel.selected();
                if first && i != gtk::INVALID_LIST_POSITION {
                    c.list.scroll_to(i, gtk::ListScrollFlags::NONE, None);
                }
            }
        });
    }
    fn show(self: &Rc<Self>) {
        let v = view_of(&self.dir);
        let (hidden, first) = config::get(|c| (c.hidden, c.dirs_first));
        let w = self.win.upgrade();
        let mut l: Vec<Entry> = self.all.borrow().iter().filter(|e| (hidden || !e.hidden()) && w.as_ref().and_then(|w| w.pick.as_ref()).is_none_or(|p| p.shows(e))).cloned().collect();
        files::sort(&mut l, &v.sort, v.desc, first);
        renew(&self.store, &l);
        self.mark();
    }
}

/// Rows as in the open folder. A click goes there and marks the file.
fn factory(me: &Weak<Col>, t: &Weak<Tab>, w: &Weak<Win>) -> gtk::SignalListItemFactory {
    let f = gtk::SignalListItemFactory::new();
    let tasks = Tasks::default();
    let (col, win) = (me.clone(), w.clone());
    f.connect_setup(move |_, o| {
        let li = o.downcast_ref::<gtk::ListItem>().unwrap();
        let (Some(col), Some(w)) = (col.upgrade(), win.upgrade()) else { return };
        let ic = FileIcon::new(24);
        col.icons.borrow_mut().push(ic.downgrade());
        let name = name_label("");
        name.set_hexpand(true);
        let c = css(hbox(10), "lrow");
        c.append(&ic);
        c.append(&name);
        c.append(&on_glyph());
        li.set_child(Some(&c));
        let l = li.downgrade();
        let at = move || l.upgrade().and_then(|l| l.item()).map(|o| entry(&o));
        // the full name appears only where it did not fit
        name.set_has_tooltip(true);
        let a = at.clone();
        name.connect_query_tooltip(move |n, _, _, _, t| {
            let e = a().filter(|_| n.layout().is_ellipsized());
            t.set_text(e.as_ref().map(|e| format::name(&e.name, e.is_dir, true)).as_deref());
            e.is_some()
        });
        let (win, a) = (win.clone(), at.clone());
        let g = gtk::GestureClick::new();
        g.set_button(0);
        g.connect_pressed(move |g, _, x, y| {
            let (Some(w), Some(e)) = (win.upgrade(), a()) else { return };
            g.set_state(gtk::EventSequenceState::Claimed);
            let b = g.current_button();
            // this column may be gone afterwards, the list that holds it not
            let from = g.widget().and_then(|c| w.tab().strip().and_then(|s| c.compute_point(&s.outer, &gtk::graphene::Point::new(x as f32, y as f32))));
            glib::idle_add_local_once(move || pressed(&w, &e, b, from));
        });
        c.add_controller(g);
        work::accept(&w, &c, true, move || at().filter(|e| e.is_dir).map(|e| e.path));
    });
    let (tab, ts) = (t.clone(), tasks.clone());
    f.connect_bind(move |_, o| {
        let li = o.downcast_ref::<gtk::ListItem>().unwrap();
        let (Some(t), Some(c)) = (tab.upgrade(), li.child()) else { return };
        let e = entry(&li.item().unwrap());
        let ic = c.first_child().and_downcast::<FileIcon>().unwrap();
        let name = ic.next_sibling().and_downcast::<gtk::Label>().unwrap();
        name.set_text(&format::name(&e.name, e.is_dir, config::get(|c| c.ext)));
        c.last_child().unwrap().set_visible(e.is_dir);
        li.set_accessible_label(&e.name);
        if let Some(h) = t.fill_icon(&ic, &e, icon_px(&view_of(&t.dir()))) {
            ts.borrow_mut().entry(li.clone()).or_default().push(h);
        }
    });
    f.connect_unbind(move |_, o| drop_tasks(&tasks, o));
    f
}
/// Says that a folder leads on.
pub fn on_glyph() -> Glyph {
    css(Glyph::sized(if rtl() { "back" } else { "fwd" }, 12), "dim")
}
fn pressed(w: &Rc<Win>, e: &Entry, button: u32, from: Option<gtk::graphene::Point>) {
    if button == 2 {
        if e.is_dir {
            w.new_tab(e.path.clone(), false);
        }
        return;
    }
    if button == 1 && config::get(|c| c.click == "single") {
        if !e.is_dir {
            w.go_to_file(&e.path);
        }
        return w.open_entry(e);
    }
    w.go_to_file(&e.path);
    if button == 1 {
        CLICK.set(Some((e.path.clone(), glib::monotonic_time() / 1000)));
        return;
    }
    // the menu is for what is marked, so that comes first
    let (w, p) = (w.clone(), e.path.clone());
    glib::timeout_add_local_once(Duration::from_millis(120), move || {
        let t = w.tab();
        if let (Some(at), Some(s), [x]) = (from, t.strip(), &t.selected()[..]) {
            if x.path == p {
                w.file_menu(s.outer.upcast_ref(), at.x() as f64, at.y() as f64);
            }
        }
    });
}
