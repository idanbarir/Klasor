//! One tab: its folder, history, selection and the view of its files.

use crate::cols::{self, Known, Strip};
use crate::config::{self, View};
use crate::files::{self, Entry, Loaded, Stop};
use crate::i18n::{count, tr, trn};
use crate::icons::FileIcon;
use crate::ui::*;
use crate::window::Win;
use crate::{format, icons, system, thumbs};
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::ops::Range;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq)]
pub enum State {
    Loading,
    Ready,
    Denied,
    Gone,
    Broken,
}
pub struct Tab {
    pub root: gtk::Overlay,
    /// The list with a line above it that names the folder, for split tabs.
    pub pane: gtk::Box,
    pub head: gtk::Box,
    name: gtk::Label,
    path: gtk::Label,
    /// Above search results: names or contents.
    pub seek: gtk::Box,
    pub seek_names: gtk::Button,
    pub seek_inside: gtk::Button,
    seek_note: gtk::Label,
    /// Half the room: fewer columns.
    pub half: Cell<bool>,
    /// Not the one that keys and buttons work on.
    pub aside: Cell<bool>,
    scroll: gtk::ScrolledWindow,
    empty: gtk::Box,
    /// Over the end of the headings: which columns to show.
    pick_cols: gtk::Button,
    /// The dates in the table have the hour with them.
    timed: Cell<bool>,
    pub hist: RefCell<Vec<PathBuf>>,
    pub at: Cell<usize>,
    pub query: RefCell<String>,
    all: RefCell<Vec<Entry>>,
    store: gio::ListStore,
    heads: gtk::SortListModel,
    pub sel: gtk::MultiSelection,
    pub state: Cell<State>,
    stop: RefCell<Stop>,
    monitor: RefCell<Option<gio::FileMonitor>>,
    again: Cell<bool>,
    icons: RefCell<Vec<glib::WeakRef<FileIcon>>>,
    typed: RefCell<(String, i64)>,
    /// Cells of the name column that exist now, to rename in and to repaint.
    cells: RefCell<Vec<(glib::WeakRef<gtk::ListItem>, glib::WeakRef<gtk::Box>)>>,
    /// All cells, to find the file under the pointer.
    wired: RefCell<Vec<(glib::WeakRef<gtk::ListItem>, glib::WeakRef<gtk::Box>)>>,
    /// To be marked, and perhaps renamed, once the folder is read.
    after: RefCell<Option<(Vec<PathBuf>, bool)>>,
    /// ... but not if something else was marked meanwhile.
    pub shy: Cell<bool>,
    /// ... and only if they are in sight. The list does not go to them.
    calm: Cell<bool>,
    /// Files that Klasor itself takes away now. Then the one after them is
    /// marked, which is where the work goes on.
    pub leaving: RefCell<HashSet<PathBuf>>,
    /// What the list shows: the folder, what was searched and the order.
    shown: RefCell<Option<(PathBuf, String, View)>>,
    /// Counts the times the list was sent to another place.
    moved: Cell<u32>,
    /// The field in which a name is being changed. Until it is gone the list
    /// stays as it is, or a file that arrives would take away what was typed.
    naming: RefCell<Option<glib::WeakRef<gtk::Entry>>>,
    late: Cell<bool>,
    /// Counts events; a pending click-to-rename is dropped when it moves on.
    pub slow: Cell<u32>,
    takes: Cell<bool>,
    /// Size of the text now, in percent.
    percent: Cell<i32>,
    /// Widths of the columns at 100%.
    widths: RefCell<HashMap<String, f64>>,
    /// The columns around the list, in that view.
    strip: RefCell<Option<Rc<Strip>>>,
    /// The folder that `all` was read from, if not a search.
    have: RefCell<Option<PathBuf>>,
    /// Marks the first file once the folder is read.
    pub first: Cell<bool>,
}

// Folders that were entered from columns are shown in columns too, whatever
// their own view is. That lasts while one goes on from there.
thread_local!(static LENT: RefCell<HashSet<PathBuf>> = RefCell::default());
pub fn lend(p: &Path, on: bool) {
    LENT.with(|l| if on { l.borrow_mut().insert(p.into()) } else { l.borrow_mut().remove(p) });
}
pub fn lend_none() {
    LENT.take();
}

/// The recent files keep a view of their own in any case: by last use. So do
/// the files with a tag.
fn view_key(c: &config::Config, p: &Path) -> String {
    if c.per_folder || system::is_list(p) { p.to_string_lossy().into_owned() } else { "*".into() }
}
/// How a folder is shown now.
pub fn view_of(p: &Path) -> View {
    let mut v = own_view(p);
    if !system::is_list(p) && LENT.with(|l| l.borrow().contains(p)) {
        v.view = "columns".into();
    }
    v
}
/// Its own memory, or the defaults.
fn own_view(p: &Path) -> View {
    config::get(|c| {
        let key = view_key(c, p);
        if let Some(v) = c.views.get(&key) {
            return v.clone();
        }
        let pics = c.per_folder && system::special("pictures").is_some_and(|d| p.starts_with(d));
        if system::is_recent(p) {
            return View { view: c.default_view.clone(), sort: "modified".into(), desc: true, group: "day".into(), ..View::default() };
        }
        View { view: if pics { "icons".into() } else { c.default_view.clone() }, zoom: if pics { 110 } else { 64 }, ..View::default() }
    })
}
pub fn set_view(p: &Path, f: impl FnOnce(&mut View)) {
    let mut v = own_view(p);
    f(&mut v);
    config::set(|c| {
        if c.views.len() > 500 {
            let k = c.views.keys().next().cloned().unwrap();
            c.views.remove(&k);
        }
        let k = view_key(c, p);
        c.views.insert(k, v);
    });
}

pub fn entry(o: &glib::Object) -> Entry {
    o.downcast_ref::<glib::BoxedAnyObject>().unwrap().borrow::<Entry>().clone()
}
/// The size a folder starts with.
pub fn normal_zoom(p: &Path) -> i32 {
    let pics = config::get(|c| c.per_folder) && system::special("pictures").is_some_and(|d| p.starts_with(d));
    if pics { 110 } else { 64 }
}
/// Text grows with the icons, in steps of 5%. At the sizes folders start
/// with it is 100%; big pictures alone do not call for big names.
fn text_percent(v: &View) -> i32 {
    let z = v.zoom as f64;
    let calm = if v.view == "icons" { 110. } else { 64. };
    let p = if z < 64. { 100. - (64. - z) * 0.7 } else if z <= calm { 100. } else { 100. + (z - calm) * if v.view == "icons" { 0.7 } else { 0.8 } };
    (p / 5.).round() as i32 * 5
}
pub fn scaled(w: f64, percent: i32) -> i32 {
    (w * percent as f64 / 100.).round() as i32
}
pub fn icon_px(v: &View) -> i32 {
    if v.view == "icons" { v.zoom } else { (v.zoom as f64 * 0.4 + 2.).round() as i32 }
}

/// What turns one list into the other: where in the old one, how many go, and
/// which of the new ones come there. What stays the same is not touched.
fn changes(old: &[Entry], new: &[Entry]) -> Vec<(usize, usize, Range<usize>)> {
    let place = |l: &[Entry]| -> HashMap<PathBuf, usize> { l.iter().enumerate().map(|(i, e)| (e.path.clone(), i)).collect() };
    let (mut before, mut after) = (place(old), place(new));
    let (mut i, mut j) = (0, 0);
    let mut v: Vec<(usize, usize, Range<usize>)> = vec![];
    let mut open = false;
    while i < old.len() || j < new.len() {
        if let (Some(a), Some(b)) = (old.get(i), new.get(j)) {
            if a.same(b) {
                (i, j, open) = (i + 1, j + 1, false);
                continue;
            }
        }
        if !open {
            v.push((i, 0, j..j));
            open = true;
        }
        let run = v.last_mut().unwrap();
        // where each of the two is in the other list, if it is still to come
        let (to, from) = (old.get(i).and_then(|e| after.get(&e.path).copied()), new.get(j).and_then(|e| before.get(&e.path).copied()));
        let (gone, came) = match (to, from) {
            // one that went away, or that comes only much later
            _ if i < old.len() && to.is_none() => (true, false),
            _ if j < new.len() && from.is_none() => (false, true),
            (Some(t), Some(f)) if t == j && f == i => (true, true),
            (Some(t), Some(f)) => if t - j >= f - i { (true, false) } else { (false, true) },
            _ => (i < old.len(), j < new.len()),
        };
        if gone {
            before.remove(&old[i].path);
            run.1 += 1;
            i += 1;
        }
        if came {
            after.remove(&new[j].path);
            run.2.end += 1;
            j += 1;
        }
    }
    v
}
/// Replaces only what differs, so that the rest keeps its place on the
/// screen. Says if there was any.
pub fn renew(store: &gio::ListStore, l: &[Entry]) -> bool {
    let old: Vec<Entry> = (0..store.n_items()).filter_map(|i| store.item(i)).map(|o| entry(&o)).collect();
    let mut v = changes(&old, l);
    // when next to everything is new, it is quicker in one go
    if let (true, Some(a), Some(z)) = (v.len() > 200, v.first().cloned(), v.last().cloned()) {
        v = vec![(a.0, z.0 + z.1 - a.0, a.2.start..z.2.end)];
    }
    // from the end, so that the places before stay right
    for (at, gone, come) in v.iter().rev() {
        let new: Vec<_> = l[come.clone()].iter().map(|e| glib::BoxedAnyObject::new(e.clone())).collect();
        store.splice(*at as u32, *gone as u32, &new);
    }
    !v.is_empty()
}

/// Which file takes over when those that were marked are gone: the one after
/// the last of them, or else the one before.
fn neighbor(before: &[PathBuf], gone: &HashSet<PathBuf>, now: impl Fn(&PathBuf) -> Option<usize>) -> Option<usize> {
    let last = before.iter().rposition(|p| gone.contains(p))?;
    before[last..].iter().find_map(&now).or_else(|| before[..last].iter().rev().find_map(&now))
}
/// How far down the list is when what was at the top of the window is there
/// again. In a grid, where rows hold several files, that is where it was.
fn place_after(before: &[PathBuf], y: f64, tall: f64, now: impl Fn(&PathBuf) -> Option<usize>) -> f64 {
    let row = tall / before.len().max(1) as f64;
    // several files in a row make it seem lower than any row is
    if row < 18. {
        return y;
    }
    let top = (y / row) as usize;
    let Some((i, n)) = before.iter().enumerate().skip(top).find_map(|(i, p)| Some((i, now(p)?))) else { return y };
    (y + (n as f64 - i as f64) * row).max(0.)
}

/// The box of a cell that has the name in it, beside the icon.
fn texts_in(c: &gtk::Box) -> Option<gtk::Box> {
    c.first_child()?.next_sibling().and_downcast()
}

pub type Tasks = Rc<RefCell<HashMap<gtk::ListItem, Vec<glib::JoinHandle<()>>>>>;

impl Tab {
    pub fn new(p: PathBuf) -> Rc<Tab> {
        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        // adds the headings; the order is already right and stays as it is
        let heads = gtk::SortListModel::new(Some(store.clone()), None::<gtk::Sorter>);
        let scroll = css(gtk::ScrolledWindow::new(), "files");
        scroll.set_vexpand(true);
        scroll.set_hexpand(true);
        // right to left, a list too wide for the window starts at its right end,
        // where the names are, and keeps its place from there
        let (a, end) = (scroll.hadjustment(), Rc::new(Cell::new((0., 0.))));
        let room = |a: &gtk::Adjustment| a.upper() - a.page_size();
        let e = end.clone();
        let view = scroll.downgrade();
        a.connect_changed(move |a| {
            let (a, e, view) = (a.clone(), e.clone(), view.clone());
            glib::idle_add_local_once(move || {
                if crate::i18n::rtl() {
                    let left = e.get().0;
                    e.set((left, room(&a)));
                    a.set_value(room(&a) - left);
                    // when it all fits again, GTK leaves the columns where
                    // they were scrolled to until they are laid out anew
                    if let Some(c) = view.upgrade().and_then(|s| s.child()) {
                        c.queue_allocate();
                    }
                }
            });
        });
        a.connect_value_changed(move |a| {
            // only the user's own scrolling, not the window's changes of size
            if room(a) == end.get().1 {
                end.set((room(a) - a.value(), room(a)));
            }
        });
        let root = gtk::Overlay::new();
        root.set_child(Some(&scroll));
        let empty = vbox(4);
        empty.set_can_target(false);
        empty.set_halign(gtk::Align::Center);
        empty.set_valign(gtk::Align::Start);
        empty.set_margin_top(110);
        root.add_overlay(&empty);
        let pick_cols = css(button("cols", None, tr("choose_cols"), || {}), "pickcols");
        pick_cols.set_halign(gtk::Align::End);
        pick_cols.set_valign(gtk::Align::Start);
        root.add_overlay(&pick_cols);
        let head = css(hbox(8), "panehead");
        let (name, path) = (css(name_label(""), "bold"), css(name_label(""), "dim small"));
        path.set_ellipsize(gtk::pango::EllipsizeMode::Start);
        path.set_hexpand(true);
        head.append(&name);
        head.append(&path);
        head.set_visible(false);
        let pane = vbox(0);
        pane.set_size_request(150, -1);
        pane.append(&head);
        let seek = css(hbox(6), "seek");
        seek.append(&css(label(tr("seek_in")), "dim"));
        let seek_names = css(gtk::Button::with_label(tr("seek_names")), "seg");
        let seek_inside = css(gtk::Button::with_label(tr("seek_inside")), "seg");
        let seek_note = css(name_label(""), "dim small");
        seek_note.set_margin_start(6);
        seek.append(&seek_names);
        seek.append(&seek_inside);
        seek.append(&seek_note);
        seek.set_visible(false);
        pane.append(&seek);
        pane.append(&root);
        Rc::new(Tab {
            root,
            pane,
            head,
            name,
            path,
            seek,
            seek_names,
            seek_inside,
            seek_note,
            half: Cell::new(false),
            aside: Cell::new(false),
            scroll,
            empty,
            pick_cols,
            timed: Cell::new(false),
            hist: RefCell::new(vec![p]),
            at: Cell::new(0),
            query: RefCell::default(),
            all: RefCell::default(),
            sel: gtk::MultiSelection::new(Some(heads.clone())),
            store,
            heads,
            state: Cell::new(State::Loading),
            stop: RefCell::default(),
            monitor: RefCell::default(),
            again: Cell::new(false),
            icons: RefCell::default(),
            typed: RefCell::default(),
            cells: RefCell::default(),
            wired: RefCell::default(),
            after: RefCell::default(),
            shy: Cell::new(false),
            calm: Cell::new(false),
            leaving: RefCell::default(),
            shown: RefCell::default(),
            moved: Cell::new(0),
            naming: RefCell::default(),
            late: Cell::new(false),
            slow: Cell::new(0),
            takes: Cell::new(false),
            percent: Cell::new(100),
            widths: RefCell::default(),
            strip: RefCell::default(),
            have: RefCell::default(),
            first: Cell::new(false),
        })
    }
    pub fn strip(&self) -> Option<Rc<Strip>> {
        self.strip.borrow().clone()
    }
    /// Are there columns around the list now?
    pub fn in_columns(&self) -> bool {
        self.strip.borrow().as_ref().is_some_and(|s| !s.alone())
    }
    pub fn dir(&self) -> PathBuf {
        self.hist.borrow()[self.at.get()].clone()
    }
    /// The line above the list, in a split tab.
    pub fn name_side(&self, split: bool, on: bool) {
        self.head.set_visible(split);
        self.aside.set(split && !on);
        let d = self.dir();
        self.name.set_text(&crate::system::title(&d));
        self.path.set_text(&d.parent().filter(|_| !system::is_list(&d)).map_or(String::new(), system::shown));
        self.head.set_tooltip_text((!system::is_list(&d)).then_some(&*d.to_string_lossy()));
        if on { self.pane.add_css_class("on") } else { self.pane.remove_css_class("on") }
    }
    pub fn len(&self) -> u32 {
        self.store.n_items()
    }
    pub fn selected(&self) -> Vec<Entry> {
        let s = self.sel.selection();
        let mut v = vec![];
        if let Some((it, first)) = gtk::BitsetIter::init_first(&s) {
            v.push(first);
            v.extend(it);
        }
        v.into_iter().filter_map(|i| self.store.item(i)).map(|o| entry(&o)).collect()
    }
    pub fn item(&self, i: u32) -> Option<Entry> {
        self.store.item(i).map(|o| entry(&o))
    }
    pub fn focus(&self) {
        // stay on the marked file, if there is one
        if let Some((_, i)) = gtk::BitsetIter::init_first(&self.sel.selection()).filter(|_| self.selected().len() == 1) {
            return self.go_to(i);
        }
        if let Some(c) = self.scroll.child() {
            c.grab_focus();
        }
    }

    /// Reads the folder (or runs the search) again on a worker thread.
    pub fn load(self: &Rc<Self>, w: &Rc<Win>, select: Option<PathBuf>) {
        self.stop.borrow().store(true, Ordering::Relaxed);
        let stop: Stop = Arc::new(AtomicBool::new(false));
        self.stop.replace(stop.clone());
        let (dir, q) = (self.dir(), self.query.borrow().trim().to_string());
        let (hidden, near) = config::get(|c| (c.hidden, c.search_near));
        self.state.set(State::Loading);
        let inside = self.inside();
        let recent = system::is_recent(&dir);
        // files with a tag: the page of one, or a search for "#tag"
        let tagged = self.tagged();
        self.seek.set_visible(!q.is_empty() && !recent && tagged.is_none() && crate::pack::split(&dir).is_none());
        for (b, on) in [(&self.seek_names, !inside), (&self.seek_inside, inside)] {
            if on { b.add_css_class("on") } else { b.remove_css_class("on") }
        }
        self.seek_note.set_text("");
        if let Some(s) = self.strip() {
            s.set_alone(!q.is_empty() || system::is_list(&dir));
            s.load();
        }
        let (tab, win, my) = (self.clone(), w.clone(), stop.clone());
        if q.is_empty() || recent || tagged.is_some() {
            let (tx, rx) = async_channel::unbounded();
            let (d, d2) = (dir.clone(), dir.clone());
            // the list is read here, as GTK wants; the files on the thread
            let list = recent.then(|| system::recent().unwrap_or_default());
            let (known, listed) = (crate::tags::known(), recent || tagged.is_some());
            std::thread::spawn(move || {
                let send = |l| { let _ = tx.send_blocking(l); };
                match list {
                    _ if tagged.is_some() => {
                        let (names, rest, under) = tagged.unwrap();
                        files::tagged(&known, &names, under.as_deref(), &rest, near, &stop, send)
                    }
                    Some(l) => files::recent(l, &q, near, &stop, send),
                    None => files::load(&d2, &stop, send),
                }
            });
            glib::spawn_future_local(async move {
                while let Ok(l) = rx.recv().await {
                    if my.load(Ordering::Relaxed) {
                        return;
                    }
                    let (v, s) = match l {
                        // names alone are for a folder that is not on the screen yet
                        Loaded::Names(_) if tab.have.borrow().as_ref() == Some(&d) => continue,
                        Loaded::Names(v) => (v, State::Loading),
                        Loaded::Full(v) => (v, State::Ready),
                        Loaded::Denied => (vec![], State::Denied),
                        Loaded::Gone => (vec![], State::Gone),
                        Loaded::Broken => (vec![], State::Broken),
                    };
                    tab.all.replace(v);
                    tab.have.replace((!listed).then_some(d.clone()));
                    tab.state.set(s);
                    tab.show(&win);
                    if let Some(p) = &select {
                        tab.reveal(p);
                    }
                    if s == State::Ready {
                        tab.settle(&win);
                        if !listed {
                            let all = tab.all.borrow().clone();
                            crate::work::tidy(&win, &all);
                        }
                    }
                }
            });
            if listed { self.monitor.replace(None); } else { self.watch(w, &dir) }
        } else {
            self.monitor.take();
            self.all.borrow_mut().clear();
            self.have.take();
            let (tx, rx) = async_channel::unbounded();
            if inside {
                let seen: Arc<AtomicU64> = Arc::default();
                let s = seen.clone();
                std::thread::spawn(move || crate::find::contents(&dir, &q, hidden, near, &stop, &s, move |e| { let _ = tx.send_blocking(vec![e]); }));
                // how far it got
                let (t, my) = (Rc::downgrade(self), my.clone());
                glib::timeout_add_local(std::time::Duration::from_millis(250), move || {
                    let Some(t) = t.upgrade().filter(|_| !my.load(Ordering::Relaxed)) else { return glib::ControlFlow::Break };
                    t.seek_note.set_text(&trn("seek_seen", format::group(seen.load(Ordering::Relaxed) as usize)));
                    if t.state.get() == State::Loading { glib::ControlFlow::Continue } else { glib::ControlFlow::Break }
                });
            } else {
                std::thread::spawn(move || files::search(&dir, &q, hidden, near, &stop, |b| { let _ = tx.send_blocking(b); }));
            }
            glib::spawn_future_local(async move {
                tab.show(&win);
                while let Ok(b) = rx.recv().await {
                    if my.load(Ordering::Relaxed) {
                        return;
                    }
                    tab.all.borrow_mut().extend(b);
                    // what gathered meanwhile is shown in one go
                    glib::timeout_future(std::time::Duration::from_millis(60)).await;
                    while let Ok(b) = rx.try_recv() {
                        tab.all.borrow_mut().extend(b);
                    }
                    if my.load(Ordering::Relaxed) {
                        return;
                    }
                    tab.show(&win);
                }
                if !my.load(Ordering::Relaxed) {
                    tab.state.set(State::Ready);
                    tab.show(&win);
                }
            });
        }
    }
    /// The tags whose files are listed now, what their names contain, and
    /// the folder they are in, if not anywhere.
    fn tagged(&self) -> Option<(Vec<String>, String, Option<PathBuf>)> {
        let (dir, q) = (self.dir(), self.query.borrow().trim().to_string());
        let asked = crate::tags::query(&q);
        if let Some(t) = crate::tags::of_page(&dir) {
            let (mut names, rest) = asked.unwrap_or((vec![], q));
            names.push(t.into());
            return Some((names, rest, None));
        }
        if system::is_recent(&dir) || crate::pack::split(&dir).is_some() {
            return None;
        }
        asked.map(|(n, rest)| (n, rest, Some(dir)))
    }
    /// Is it the contents of files that are searched now?
    pub fn inside(&self) -> bool {
        config::get(|c| c.search_inside) && !self.query.borrow().trim().is_empty() && self.tagged().is_none() && !system::is_recent(&self.dir()) && crate::pack::split(&self.dir()).is_none()
    }
    /// Follows changes made by other programs.
    fn watch(self: &Rc<Self>, w: &Rc<Win>, dir: &Path) {
        let m = gio::File::for_path(dir).monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE).ok();
        if let Some(m) = &m {
            let (tab, win) = (Rc::downgrade(self), Rc::downgrade(w));
            m.connect_changed(move |_, _, _, _| if let Some(t) = tab.upgrade() { t.load_soon(win.clone()) });
        }
        self.monitor.replace(m);
    }
    /// Reads it again soon, however many changes are reported till then.
    pub fn load_soon(self: &Rc<Self>, win: std::rc::Weak<Win>) {
        if self.again.replace(true) {
            return;
        }
        let tab = Rc::downgrade(self);
        glib::timeout_add_local_once(std::time::Duration::from_millis(350), move || {
            if let (Some(t), Some(w)) = (tab.upgrade(), win.upgrade()) {
                t.again.set(false);
                t.load(&w, None);
            }
        });
    }
    pub fn close(&self) {
        self.stop.borrow().store(true, Ordering::Relaxed);
        self.monitor.take();
    }

    /// Filters, sorts and shows what was read. Only the part of the list
    /// that differs is replaced, so scrolling and selection stay put.
    pub fn show(self: &Rc<Self>, w: &Rc<Win>) {
        if self.naming() {
            return self.late.set(true);
        }
        let v = view_of(&self.dir());
        let (hidden, first) = config::get(|c| (c.hidden, c.dirs_first));
        let mut l: Vec<Entry> = self.all.borrow().iter().filter(|e| (hidden || !e.hidden()) && w.pick.as_ref().is_none_or(|p| p.shows(e))).cloned().collect();
        files::group(&mut l, &v.group, &v.sort, v.desc, first, glib::DateTime::now_local().map_or(0, |d| d.to_unix()));
        let near = files::near_last(&mut l);
        files::sort(&mut l, &v.sort, v.desc, first);
        self.head_by(v.group != "none" || near > 0);
        if !self.inside() {
            self.seek_note.set_text(&if near > 0 { count("near1", "nears", near) } else { String::new() });
        }
        let now = Some((self.dir(), self.query.borrow().clone(), v.clone()));
        let again = self.shown.replace(now.clone()) == now;
        let keep: HashSet<PathBuf> = self.selected().into_iter().map(|e| e.path).collect();
        let before: Vec<PathBuf> = if again { (0..self.len()).filter_map(|i| self.item(i)).map(|e| e.path).collect() } else { vec![] };
        let (typing, a) = (self.has_focus(), self.scroll.vadjustment());
        let (y, tall) = (a.value(), a.upper());
        if renew(&self.store, &l) {
            let at: HashMap<&PathBuf, usize> = l.iter().enumerate().map(|(i, e)| (&e.path, i)).collect();
            if !keep.is_empty() {
                let (s, m) = (gtk::Bitset::new_empty(), gtk::Bitset::new_range(0, l.len() as u32));
                keep.iter().filter_map(|p| at.get(p)).for_each(|i| { s.add(*i as u32); });
                self.sel.set_selection(&s, &m);
                if s.is_empty() && again {
                    let ours = keep.iter().all(|p| self.leaving.borrow().contains(p));
                    if let Some(i) = neighbor(&before, &keep, |p| at.get(p).copied()) {
                        self.stand_on(i as u32, ours, typing);
                    }
                }
            }
            if again {
                self.stay(place_after(&before, y, tall, |p| at.get(p).copied()));
            }
        }
        if let Some(s) = self.strip() {
            s.show();
            s.follow();
        }
        self.message(l.is_empty());
        w.tab_changed(self);
    }
    fn has_focus(&self) -> bool {
        self.scroll.root().and_then(|r| r.focus()).is_some_and(|f| f.is_ancestor(&self.scroll))
    }
    /// Puts the keyboard on this file, and marks it if asked to, without
    /// scrolling there.
    fn stand_on(&self, i: u32, mark: bool, focus: bool) {
        let mut f = gtk::ListScrollFlags::NONE;
        f.set(gtk::ListScrollFlags::SELECT, mark);
        f.set(gtk::ListScrollFlags::FOCUS, focus && !self.aside.get());
        let how = gtk::ScrollInfo::new();
        how.set_enable_vertical(false);
        how.set_enable_horizontal(false);
        self.scroll_to(i, f, Some(how));
    }
    /// Takes the list back if it jumped when some of it was replaced. GTK
    /// goes to the beginning when the file that had the keyboard is gone.
    fn stay(self: &Rc<Self>, y: f64) {
        let (t, n) = (Rc::downgrade(self), self.moved.get());
        glib::idle_add_local_once(move || {
            let Some(t) = t.upgrade().filter(|t| t.moved.get() == n) else { return };
            let a = t.scroll.vadjustment();
            if (a.value() - y).abs() > a.page_size() / 4. {
                a.set_value(y);
            }
        });
    }
    fn naming(&self) -> bool {
        self.naming.borrow().as_ref().and_then(|f| f.upgrade()).is_some_and(|f| f.root().is_some())
    }
    fn head_by(&self, on: bool) {
        if on == self.heads.section_sorter().is_some() {
            return;
        }
        let s = on.then(|| gtk::CustomSorter::new(|a, b| {
            let g = |o: &glib::Object| o.downcast_ref::<glib::BoxedAnyObject>().unwrap().borrow::<Entry>().group.as_ref().map(|g| g.0);
            g(a).cmp(&g(b)).into()
        }));
        self.heads.set_section_sorter(s.as_ref());
        // headings that come and go with what is found
        if let Some(cv) = self.scroll.child().and_downcast::<gtk::ColumnView>() {
            cv.set_header_factory(on.then(Self::header).as_ref());
        } else if let Some(lv) = self.scroll.child().and_downcast::<gtk::ListView>() {
            lv.set_header_factory(on.then(Self::header).as_ref());
        }
    }
    /// The heading over a group: its name and how many are in it.
    fn header() -> gtk::SignalListItemFactory {
        let f = gtk::SignalListItemFactory::new();
        f.connect_setup(|_, o| {
            let h = o.downcast_ref::<gtk::ListHeader>().unwrap();
            let b = css(hbox(8), "group");
            b.append(&css(name_label(""), "bold"));
            b.append(&css(name_label(""), "dim small"));
            h.set_child(Some(&b));
        });
        f.connect_bind(|_, o| {
            let h = o.downcast_ref::<gtk::ListHeader>().unwrap();
            let Some(e) = h.item().map(|o| entry(&o)) else { return };
            let a = h.child().and_then(|c| c.first_child()).and_downcast::<gtk::Label>().unwrap();
            a.set_text(e.group.as_ref().map_or("", |g| &g.1));
            a.next_sibling().and_downcast::<gtk::Label>().unwrap().set_text(&h.n_items().to_string());
        });
        f
    }
    fn message(&self, none: bool) {
        clear(&self.empty);
        let busy = self.state.get() == State::Loading;
        let search = !self.query.borrow().trim().is_empty();
        let (a, b) = match self.state.get() {
            _ if !none => return,
            State::Denied => (tr("denied"), ""),
            State::Gone => (tr("gone"), ""),
            State::Broken => (tr("f_archive"), ""),
            _ if search && busy => (tr("searching"), ""),
            _ if busy => return,
            _ if search && (system::is_list(&self.dir()) || self.tagged().is_some()) => (tr("no_results"), ""),
            _ if search => (tr("no_results"), tr(if self.inside() { "seek_none" } else { "no_results_sub" })),
            _ if system::is_recent(&self.dir()) => if system::recent().is_some() { (tr("re_empty"), tr("re_empty_note")) } else { (tr("re_off"), tr("re_off_note")) },
            _ if self.tagged().is_some() => (tr("tg_empty"), tr("tg_empty_note")),
            _ => (tr("empty"), ""),
        };
        // a column says it as quietly as those beside it
        let small = self.in_columns();
        self.empty.set_margin_top(if small { 24 } else { 110 });
        self.empty.append(&css(if small { wrap_label(a) } else { label(a) }, if small { "dim" } else { "title" }));
        if !b.is_empty() {
            self.empty.append(&css(gtk::Label::new(Some(b)), "dim"));
        }
    }
    /// Marks these files when they show up.
    pub fn expect(&self, p: Vec<PathBuf>, rename: bool) {
        self.shy.set(false);
        self.calm.set(false);
        self.after.replace(Some((p, rename)));
    }
    /// The same, but the list stays where it is.
    pub fn expect_near(&self, p: Vec<PathBuf>) {
        self.expect(p, false);
        self.calm.set(true);
    }
    fn settle(self: &Rc<Self>, w: &Rc<Win>) {
        if self.naming() {
            return;
        }
        if self.first.take() && self.len() > 0 && self.after.borrow().is_none() {
            return self.go_to(0);
        }
        let Some((p, rename)) = self.after.take() else { return };
        if self.shy.take() && !self.sel.selection().is_empty() {
            return;
        }
        let want: HashSet<&PathBuf> = p.iter().collect();
        let hits: Vec<u32> = (0..self.len()).filter(|i| self.item(*i).is_some_and(|e| want.contains(&e.path))).collect();
        let Some(first) = hits.first().copied() else { return };
        let mark = move |t: &Self| {
            let (s, m) = (gtk::Bitset::new_empty(), gtk::Bitset::new_range(0, t.len()));
            hits.iter().for_each(|i| { s.add(*i); });
            t.sel.set_selection(&s, &m);
        };
        if self.calm.take() {
            let (t, n) = (self.clone(), self.len());
            // what is marked out of sight could be deleted unseen
            glib::timeout_add_local_once(std::time::Duration::from_millis(80), move || if t.len() == n && t.in_sight(first) {
                t.stand_on(first, true, t.has_focus());
                mark(&t);
            });
            return;
        }
        self.go_to(first);
        mark(self);
        if rename {
            let (t, w) = (self.clone(), w.clone());
            // once the row has its place on the screen
            glib::timeout_add_local_once(std::time::Duration::from_millis(60), move || t.rename(&w));
        }
    }
    /// Turns the marked file's name into a field.
    pub fn rename(self: &Rc<Self>, w: &Rc<Win>) {
        if w.in_archive() {
            return;
        }
        let s = self.selected();
        if s.len() > 1 {
            return crate::dialogs::rename_many(w, s);
        }
        let [e] = &s[..] else { return };
        let i = gtk::BitsetIter::init_first(&self.sel.selection()).map_or(0, |x| x.1);
        let Some(cell) = self.cells.borrow().iter().find(|c| c.0.upgrade().is_some_and(|l| l.item().is_some() && l.position() == i)).and_then(|c| c.1.upgrade()) else { return };
        let Some(texts) = texts_in(&cell) else { return };
        let Some(name) = texts.first_child().filter(|n| n.is::<gtk::Label>()) else { return };
        let f = gtk::Entry::new();
        f.set_text(&e.name);
        f.set_hexpand(true);
        f.set_width_chars(8);
        describe(&f, tr("rename"));
        name.set_visible(false);
        texts.prepend(&f);
        self.naming.replace(Some(f.downgrade()));
        self.late.set(false);
        let done = Rc::new(Cell::new(false));
        let end = {
            let (f, name, texts, w, p, t) = (f.downgrade(), name.downgrade(), texts.downgrade(), w.clone(), e.path.clone(), self.clone());
            move |keep: bool, focus: bool| {
                if done.replace(true) {
                    return;
                }
                // read now: the click that ended it may give the row to another file
                let Some(new) = f.upgrade().map(|f| f.text().trim().to_string()) else { return };
                let (f, name, texts, w, p, t) = (f.clone(), name.clone(), texts.clone(), w.clone(), p.clone(), t.clone());
                // the field is still handling its own event
                glib::idle_add_local_once(move || {
                    if focus {
                        t.focus();
                    }
                    if let (Some(f), Some(x)) = (f.upgrade(), texts.upgrade()) {
                        if f.parent().as_ref() == Some(x.upcast_ref()) {
                            x.remove(&f);
                            if let Some(n) = name.upgrade() {
                                n.set_visible(true);
                            }
                        }
                    }
                    if t.late.take() {
                        t.show(&w);
                        t.settle(&w);
                    }
                    if keep {
                        crate::work::rename(&w, p, new, !focus);
                    }
                });
            }
        };
        let x = end.clone();
        f.connect_activate(move |_| x(true, true));
        let k = gtk::EventControllerKey::new();
        let x = end.clone();
        k.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape {
                x(false, true);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        f.add_controller(k);
        let fo = gtk::EventControllerFocus::new();
        fo.connect_leave(move |_| end(true, false));
        f.add_controller(fo);
        f.grab_focus();
        let stem = if e.is_dir { e.name.chars().count() } else { format::split_ext(&e.name).0.chars().count() };
        f.select_region(0, stem as i32);
    }
    /// Shows which files wait to be moved.
    pub fn repaint(&self) {
        self.cells.borrow_mut().retain(|c| {
            let (Some(l), Some(b)) = (c.0.upgrade(), c.1.upgrade()) else { return false };
            if let Some(e) = l.item().map(|o| entry(&o)) {
                if crate::work::is_cut(&e.path) { b.add_css_class("cut") } else { b.remove_css_class("cut") }
            }
            true
        });
    }
    pub fn reveal(&self, p: &Path) {
        let Some(i) = (0..self.store.n_items()).find(|i| self.item(*i).is_some_and(|e| e.path == p)) else { return };
        self.go_to(i);
    }
    /// Allows or prevents selecting by drawing a frame.
    fn frame(&self, on: bool) {
        let c = self.scroll.child();
        if let Some(v) = c.and_downcast_ref::<gtk::ColumnView>() {
            v.set_enable_rubberband(on);
        } else if let Some(v) = c.and_downcast_ref::<gtk::GridView>() {
            v.set_enable_rubberband(on);
        } else if let Some(v) = c.and_downcast_ref::<gtk::ListView>() {
            v.set_enable_rubberband(on);
        }
    }
    pub fn go_to(&self, i: u32) {
        // the side that is not in use does not take the keyboard
        let f = if self.aside.get() { gtk::ListScrollFlags::SELECT } else { gtk::ListScrollFlags::SELECT | gtk::ListScrollFlags::FOCUS };
        self.moved.set(self.moved.get() + 1);
        self.scroll_to(i, f, None);
    }
    /// Can this file be seen now?
    fn in_sight(&self, i: u32) -> bool {
        self.cells.borrow().iter().any(|c| {
            let (Some(l), Some(b)) = (c.0.upgrade(), c.1.upgrade()) else { return false };
            l.item().is_some() && l.position() == i && b.is_mapped() && b.compute_bounds(&self.scroll).is_some_and(|r| r.y() + r.height() > 0. && r.y() < self.scroll.height() as f32)
        })
    }
    fn scroll_to(&self, i: u32, f: gtk::ListScrollFlags, how: Option<gtk::ScrollInfo>) {
        let c = self.scroll.child();
        if let Some(v) = c.and_downcast_ref::<gtk::ColumnView>() {
            v.scroll_to(i, None, f, how);
        } else if let Some(v) = c.and_downcast_ref::<gtk::GridView>() {
            v.scroll_to(i, f, how);
        } else if let Some(v) = c.and_downcast_ref::<gtk::ListView>() {
            v.scroll_to(i, f, how);
        }
    }
    /// Jumps to the next name starting with the letters typed so far.
    pub fn type_ahead(&self, c: char) -> bool {
        let now = glib::monotonic_time() / 1000;
        let mut t = self.typed.borrow_mut();
        if now - t.1 > 900 {
            t.0.clear();
        }
        if t.0.is_empty() && c == ' ' {
            return false;
        }
        t.0.extend(c.to_lowercase());
        t.1 = now;
        let n = self.store.n_items();
        // the same letter again steps through the matches
        let rep = t.0.chars().all(|x| t.0.starts_with(x)) && t.0.chars().count() > 1;
        // names with vowel points or accents are found without typing them
        let find = |q: &str, from: u32| {
            let plain = crate::find::fold(q);
            (0..n).map(|i| (i + from) % n).find(|i| self.item(*i).is_some_and(|e| e.name.to_lowercase().starts_with(q) || !plain.is_empty() && crate::find::fold(&e.name).starts_with(&plain)))
        };
        let cur = gtk::BitsetIter::init_first(&self.sel.selection()).map_or(0, |x| x.1);
        let hit = find(&t.0, cur).or_else(|| rep.then(|| find(&t.0.chars().take(1).collect::<String>(), cur + 1)).flatten());
        if let Some(i) = hit {
            self.go_to(i);
        }
        true
    }
    pub fn set_zoom(&self, v: &View) {
        let px = icon_px(v);
        self.icons.borrow_mut().retain(|i| i.upgrade().map(|i| i.set_size(px)).is_some());
        self.scale_text(v);
        if let Some(s) = self.strip() {
            s.scale(text_percent(v), px);
        }
    }
    fn scale_text(&self, v: &View) {
        let (old, new) = (self.percent.get(), text_percent(v));
        if old == new {
            return;
        }
        self.scroll.remove_css_class(&format!("t{old}"));
        self.scroll.add_css_class(&format!("t{new}"));
        self.percent.set(new);
        // the columns keep their proportions
        self.learn_widths(old);
        for c in self.sized_columns() {
            let w = c.id().and_then(|i| self.widths.borrow().get(i.as_str()).copied());
            c.set_fixed_width(scaled(w.unwrap_or(120.), new));
        }
    }
    /// Notes the columns the user made wider or narrower. The others keep
    /// their exact width, so that rounding does not add up.
    fn learn_widths(&self, percent: i32) {
        for c in self.sized_columns() {
            let Some(id) = c.id() else { continue };
            let mut all = self.widths.borrow_mut();
            if all.get(id.as_str()).is_none_or(|w| scaled(*w, percent) != c.fixed_width()) {
                all.insert(id.to_string(), c.fixed_width() as f64 * 100. / percent as f64);
            }
        }
    }
    /// Every column but the name, which takes what is left.
    fn sized_columns(&self) -> Vec<gtk::ColumnViewColumn> {
        let c = self.scroll.child();
        let Some(v) = c.and_downcast_ref::<gtk::ColumnView>() else { return vec![] };
        let l = v.columns();
        (0..l.n_items()).filter_map(|i| l.item(i).and_downcast::<gtk::ColumnViewColumn>()).filter(|c| c.fixed_width() > 0 && c.id().is_some_and(|i| i != "name" && i != "end")).collect()
    }

    /// Builds the view the folder asks for.
    pub fn build(self: &Rc<Self>, w: &Rc<Win>) {
        self.build_for(w, None);
    }
    /// The same, on the way to a file that will be marked.
    pub fn build_for(self: &Rc<Self>, w: &Rc<Win>, select: Option<&Path>) {
        let v = view_of(&self.dir());
        let was = self.have.borrow().clone().map(|dir| Known { dir, all: self.all.borrow().clone(), y: self.scroll.vadjustment().value() });
        self.icons.borrow_mut().clear();
        self.cells.borrow_mut().clear();
        self.wired.borrow_mut().clear();
        // the old view goes first, so that only its text is scaled here
        self.scroll.set_child(gtk::Widget::NONE);
        self.scale_text(&v);
        self.pick_cols.set_visible(v.view == "details");
        let single = config::get(|c| c.click == "single");
        let tasks: Tasks = Rc::default();
        let act = {
            let (t, w) = (self.clone(), w.clone());
            move |i: u32| {
                if let Some(e) = t.item(i) {
                    // opening a folder replaces this very list, which must
                    // first be done with the click
                    let w = w.clone();
                    glib::idle_add_local_once(move || w.open_entry(&e));
                }
            }
        };
        let child: gtk::Widget = if v.view == "details" {
            let cv = gtk::ColumnView::new(Some(self.sel.clone()));
            cv.set_single_click_activate(single);
            cv.set_enable_rubberband(true);
            cv.connect_activate(move |_, i| act(i));
            self.columns(w, &cv, &v, &tasks);
            if v.group != "none" || self.heads.section_sorter().is_some() {
                cv.set_header_factory(Some(&Self::header()));
            }
            cv.upcast()
        } else if v.view == "columns" || v.view == "list" && v.group != "none" {
            // the grid has no headings in this GTK, so a grouped list is one column
            let lv = gtk::ListView::new(Some(self.sel.clone()), Some(self.factory(w, &v, &tasks)));
            lv.set_single_click_activate(single);
            lv.set_enable_rubberband(true);
            if v.group != "none" || self.heads.section_sorter().is_some() {
                lv.set_header_factory(Some(&Self::header()));
            }
            lv.connect_activate(move |_, i| act(i));
            css(lv, "rows").upcast()
        } else {
            let gv = gtk::GridView::new(Some(self.sel.clone()), Some(self.factory(w, &v, &tasks)));
            gv.set_single_click_activate(single);
            gv.set_enable_rubberband(true);
            gv.set_max_columns(if v.view == "icons" { 40 } else { 12 });
            gv.connect_activate(move |_, i| act(i));
            gv.upcast()
        };
        describe(&child, tr("files"));
        self.scroll.set_child(Some(&child));
        self.surround(w, &v, was, select);
        let win = w.clone();
        let old = self.scroll.observe_controllers();
        let mine: Vec<gtk::EventController> = (0..old.n_items()).filter_map(|i| old.item(i).and_downcast()).filter(|c: &gtk::EventController| c.name().as_deref() == Some("bg")).collect();
        mine.iter().for_each(|c| self.scroll.remove_controller(c));
        let g = gtk::GestureClick::new();
        g.set_name(Some("bg"));
        g.set_button(3);
        let t = self.clone();
        g.connect_pressed(move |g, _, x, y| {
            t.sel.unselect_all();
            win.folder_menu(&g.widget().unwrap(), x, y);
        });
        self.scroll.add_controller(g);
        if !self.takes.replace(true) {
            let win = Rc::downgrade(w);
            self.pick_cols.connect_clicked(move |b| if let Some(w) = win.upgrade() { choose_columns(&w, b) });
            // Ctrl with the wheel makes the files larger or smaller
            let z = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
            z.set_propagation_phase(gtk::PropagationPhase::Capture);
            let (win, t) = (Rc::downgrade(w), Rc::downgrade(self));
            z.connect_scroll(move |z, _, dy| {
                let (true, Some(w)) = (z.current_event_state().contains(gdk::ModifierType::CONTROL_MASK), win.upgrade()) else { return glib::Propagation::Proceed };
                if let Some(t) = t.upgrade() {
                    w.activate(&t);
                }
                // a wheel moves in whole steps, a touchpad in many small ones
                w.zoom_by(if z.unit() == gdk::ScrollUnit::Surface { -dy / 25. } else { -dy });
                glib::Propagation::Stop
            });
            self.scroll.add_controller(z);
            // in a window for choosing, nothing is moved by accident
            if w.pick.is_none() {
                self.drags();
            }
            let t = Rc::downgrade(self);
            self.sel.connect_selection_changed(move |_, _, _| if let Some(s) = t.upgrade().and_then(|t| t.strip()) { s.follow() });
            let t = Rc::downgrade(self);
            crate::work::accept(w, &self.scroll, false, move || t.upgrade().filter(|t| t.query.borrow().is_empty()).map(|t| t.dir()).filter(|d| !system::is_recent(d)));
        }
    }

    /// Puts the columns around the list, or takes them away.
    fn surround(self: &Rc<Self>, w: &Rc<Win>, v: &View, was: Option<Known>, select: Option<&Path>) {
        let old = self.strip();
        if v.view != "columns" {
            if let Some(s) = old {
                self.strip.take();
                s.let_go(&self.root);
                self.pane.remove(&s.outer);
                self.root.set_size_request(-1, -1);
                self.scroll.set_hscrollbar_policy(gtk::PolicyType::Automatic);
                self.pane.append(&self.root);
            }
            return;
        }
        let s = old.unwrap_or_else(|| {
            let s = Strip::new(self, w);
            self.pane.remove(&self.root);
            // names are shortened to the width of their column
            self.scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
            s.take_in(&self.root);
            self.pane.append(&s.outer);
            self.strip.replace(Some(s.clone()));
            s
        });
        let dir = self.dir();
        s.set_alone(!self.query.borrow().trim().is_empty() || system::is_list(&dir));
        s.scale(text_percent(v), icon_px(v));
        // what the columns know is shown at once, so that nothing flickers
        let known = s.known(&dir);
        let list = |all: &[Entry]| select.filter(|p| all.iter().any(|e| e.path == **p && e.is_dir && !e.vault)).map(|p| p.to_path_buf());
        let next = known.as_ref().and_then(|k| list(&k.all));
        let here = was.as_ref().is_some_and(|k| k.dir == dir);
        s.sync(was, next.as_deref());
        if here || s.alone() {
            return;
        }
        let (all, y) = known.map_or((vec![], 0.), |k| (k.all, k.y));
        self.all.replace(all);
        self.have.take();
        self.state.set(State::Loading);
        self.show(w);
        cols::scroll_later(&self.scroll, y);
        if let Some(p) = select {
            self.reveal(p);
        }
    }

    fn grabs(&self, l: &gtk::ListItem, c: &gtk::Box, x: f64, y: f64) -> bool {
        let hit = c.pick(x, y, gtk::PickFlags::DEFAULT);
        let named = c.has_css_class("tile") || c.has_css_class("lrow") || c.has_css_class("namecell");
        self.sel.is_selected(l.position()) || named && hit.is_some_and(|h| h.is::<FileIcon>() || h.is::<gtk::Label>())
    }
    /// The one source of drags, for the whole list. With one on every cell,
    /// GTK 4.14 broke its memory when the list was replaced after a click.
    fn drags(self: &Rc<Self>) {
        let d = gtk::DragSource::new();
        d.set_actions(gdk::DragAction::COPY | gdk::DragAction::MOVE);
        let (t, from) = (Rc::downgrade(self), Rc::new(RefCell::new(None::<glib::WeakRef<gtk::Widget>>)));
        let f = from.clone();
        d.connect_prepare(move |d, x, y| {
            let t = t.upgrade()?;
            let all = d.widget()?;
            let mut at = all.pick(x, y, gtk::PickFlags::DEFAULT);
            let (l, c) = loop {
                let a = at?;
                let hit = t.wired.borrow().iter().find_map(|w| w.1.upgrade().filter(|c| *c.upcast_ref::<gtk::Widget>() == a).zip(w.0.upgrade()));
                if let Some((c, l)) = hit {
                    break (l, c);
                }
                at = a.parent();
            };
            let p = all.compute_point(&c, &gtk::graphene::Point::new(x as f32, y as f32))?;
            // what is in an archive is not a file yet
            if l.item().is_none() || !t.grabs(&l, &c, p.x() as f64, p.y() as f64) || crate::pack::split(&t.dir()).is_some() {
                return None;
            }
            if !t.sel.is_selected(l.position()) {
                t.sel.select_item(l.position(), true);
            }
            f.replace(c.first_child().map(|w| w.downgrade()));
            let p: Vec<_> = t.selected().into_iter().map(|e| e.path).collect();
            Some(system::file_list(&p))
        });
        let t = Rc::downgrade(self);
        d.connect_drag_begin(move |d, _| {
            if let Some(t) = t.upgrade() {
                t.slow.set(t.slow.get() + 1);
            }
            if let Some(c) = from.take().and_then(|w| w.upgrade()) {
                d.set_icon(Some(&gtk::WidgetPaintable::new(Some(&c))), 12, 12);
            }
        });
        self.scroll.add_controller(d);
    }

    fn wire(self: &Rc<Self>, w: &Rc<Win>, cell: &gtk::Box, li: &gtk::ListItem) {
        let (t, win, l) = (self.clone(), w.clone(), li.downgrade());
        on_click(cell, 3, move |g, _, x, y| {
            let Some(l) = l.upgrade() else { return };
            g.set_state(gtk::EventSequenceState::Claimed);
            if !t.sel.is_selected(l.position()) {
                t.sel.select_item(l.position(), true);
            }
            win.file_menu(&g.widget().unwrap(), x, y);
        });
        let (t, win, l) = (self.clone(), w.clone(), li.downgrade());
        on_click(cell, 2, move |g, _, _, _| {
            if let Some(e) = l.upgrade().and_then(|l| t.item(l.position())).filter(|e| e.is_dir) {
                g.set_state(gtk::EventSequenceState::Claimed);
                win.new_tab(e.path, false);
            }
        });
        // Dragging starts on the icon or the name, or anywhere on a file that
        // is already marked. Elsewhere, pulling draws a selection frame.
        let holds = {
            let (t, l, c) = (self.clone(), li.downgrade(), cell.downgrade());
            move |x: f64, y: f64| l.upgrade().zip(c.upgrade()).is_some_and(|(l, c)| t.grabs(&l, &c, x, y))
        };
        self.wired.borrow_mut().push((li.downgrade(), cell.downgrade()));
        let press = gtk::GestureClick::new();
        press.set_propagation_phase(gtk::PropagationPhase::Capture);
        let (t, h, l, win) = (self.clone(), holds.clone(), li.downgrade(), w.clone());
        press.connect_pressed(move |g, n, x, y| {
            t.slow.set(t.slow.get() + 1);
            if let Some(e) = l.upgrade().and_then(|l| t.item(l.position())).filter(|e| cols::second_click(&e.path)) {
                let win = win.clone();
                glib::idle_add_local_once(move || win.open_entry(&e));
                return;
            }
            // a single click on the name of the one marked file renames it
            let on_name = || {
                let c = g.widget()?.downcast::<gtk::Box>().ok()?;
                let name = texts_in(&c)?.first_child()?;
                Some(c.pick(x, y, gtk::PickFlags::DEFAULT)? == name && name.is::<gtk::Label>())
            };
            let plain = !g.current_event_state().intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::SHIFT_MASK);
            let ready = config::get(|c| c.slow_rename && c.click == "double");
            if n == 1 && plain && ready && on_name() == Some(true) && l.upgrade().is_some_and(|l| t.sel.is_selected(l.position())) && t.sel.selection().size() == 1 && !win.in_trash() {
                let (t, win, at) = (t.clone(), win.clone(), t.slow.get());
                glib::timeout_add_local_once(std::time::Duration::from_millis(550), move || {
                    if t.slow.get() == at && win.window.is_active() && t.sel.selection().size() == 1 {
                        t.rename(&win);
                    }
                });
            }
            if h(x, y) {
                t.frame(false);
                let t = t.clone();
                glib::idle_add_local_once(move || t.frame(true));
            }
        });
        cell.add_controller(press);
        let (t, l) = (Rc::downgrade(self), li.downgrade());
        crate::work::accept(w, cell, true, move || {
            let e = t.upgrade()?.item(l.upgrade()?.position())?;
            e.is_dir.then_some(e.path)
        });
    }
    pub fn fill_icon(&self, ic: &FileIcon, e: &Entry, px: i32) -> Option<glib::JoinHandle<()>> {
        ic.set_size(px);
        if e.is_dir {
            if e.vault { ic.set_vault() } else { ic.set_dir() }
            return None;
        }
        let app = config::get(|c| c.icons == "app").then(|| system::default_app(e).and_then(|a| a.icon())).flatten();
        ic.set_file(&e.ext(), app);
        if !thumbs::wanted(e) {
            return None;
        }
        let want = (px as f64 * ic.scale_factor() as f64) as i32;
        if let Some(t) = thumbs::ready(e, want) {
            ic.set_thumb(t);
            return None;
        }
        let (ic, e) = (ic.downgrade(), e.clone());
        Some(glib::spawn_future_local(async move {
            if let (Some(t), Some(ic)) = (thumbs::get(&e, want).await, ic.upgrade()) {
                ic.set_thumb(t);
            }
        }))
    }
    /// Icon and name, in the arrangement of the current view.
    fn factory(self: &Rc<Self>, w: &Rc<Win>, v: &View, tasks: &Tasks) -> gtk::SignalListItemFactory {
        let f = gtk::SignalListItemFactory::new();
        let (tab, win, kind) = (self.clone(), w.clone(), v.view.clone());
        f.connect_setup(move |_, o| {
            let li = o.downcast_ref::<gtk::ListItem>().unwrap();
            let ic = FileIcon::new(24);
            tab.icons.borrow_mut().push(ic.downgrade());
            let name = name_label("");
            let sub = css(name_label(""), "dim small");
            let c = if kind == "icons" {
                name.set_wrap(true);
                name.set_wrap_mode(gtk::pango::WrapMode::WordChar);
                name.set_lines(2);
                name.set_justify(gtk::Justification::Center);
                name.set_xalign(0.5);
                name.set_halign(gtk::Align::Center);
                name.set_width_chars(13);
                name.set_max_width_chars(13);
                css(vbox(6), "tile")
            } else {
                name.set_hexpand(true);
                css(hbox(10), if kind != "details" { "lrow" } else { "namecell" })
            };
            if c.has_css_class("namecell") && !tab.half.get() {
                // however many columns there are, names stay readable
                c.set_size_request(240, -1);
            }
            c.append(&ic);
            let texts = vbox(0);
            texts.set_valign(if kind == "icons" { gtk::Align::Start } else { gtk::Align::Center });
            texts.set_hexpand(true);
            texts.append(&name);
            texts.append(&sub);
            let hit = css(name_label(""), "small hit");
            hit.set_visible(false);
            texts.append(&hit);
            c.append(&texts);
            let marks = hbox(4);
            marks.set_halign(if kind == "icons" { gtk::Align::Center } else { gtk::Align::End });
            marks.set_visible(false);
            c.append(&marks);
            if kind == "columns" {
                c.append(&cols::on_glyph());
            }
            // the full name appears only where it did not fit
            name.set_has_tooltip(true);
            let l = li.downgrade();
            name.connect_query_tooltip(move |n, _, _, _, t| {
                let e = l.upgrade().and_then(|l| l.item()).map(|o| entry(&o));
                let cut = n.layout().is_ellipsized();
                if let Some(e) = e.as_ref().filter(|_| cut) {
                    t.set_text(Some(&format::name(&e.name, e.is_dir, true)));
                }
                cut
            });
            li.set_child(Some(&c));
            tab.cells.borrow_mut().push((li.downgrade(), c.downgrade()));
            tab.wire(&win, &c, li);
        });
        let (tab, ts) = (self.clone(), tasks.clone());
        f.connect_bind(move |_, o| {
            let li = o.downcast_ref::<gtk::ListItem>().unwrap();
            let e = entry(&li.item().unwrap());
            let c = li.child().unwrap();
            let ic = c.first_child().and_downcast::<FileIcon>().unwrap();
            let texts = ic.next_sibling().unwrap();
            // a rename field left over from another file goes first
            if let Some(f) = texts.first_child().filter(|f| f.is::<gtk::Entry>()) {
                texts.downcast_ref::<gtk::Box>().unwrap().remove(&f);
            }
            let name = texts.first_child().and_downcast::<gtk::Label>().unwrap();
            name.set_visible(true);
            if crate::work::is_cut(&e.path) { c.add_css_class("cut") } else { c.remove_css_class("cut") }
            let sub = name.next_sibling().and_downcast::<gtk::Label>().unwrap();
            name.set_text(&format::name(&e.name, e.is_dir, config::get(|c| c.ext)));
            sub.set_visible(e.found_in.is_some());
            let page = e.hit.as_ref().filter(|h| h.page > 0).map(|h| format!("   {}", trn("page_of", h.page))).unwrap_or_default();
            sub.set_text(&format!("{}{page}", e.found_in.as_deref().unwrap_or("")));
            let hit = sub.next_sibling().and_downcast::<gtk::Label>().unwrap();
            // tiles have no room for it
            hit.set_visible(e.hit.is_some() && !c.has_css_class("tile"));
            if let Some(h) = &e.hit {
                let l = gtk::pango::AttrList::new();
                for (a, b) in &h.marks {
                    let mut x = gtk::pango::AttrInt::new_weight(gtk::pango::Weight::Bold);
                    x.set_start_index(*a);
                    x.set_end_index(*b);
                    l.insert(x);
                }
                hit.set_text(&h.text);
                hit.set_tooltip_text(Some(&h.text));
                hit.set_attributes(Some(&l));
            }
            if let Some(m) = texts.next_sibling().and_downcast::<gtk::Box>() {
                crate::tagging::marks(&m, &e.tags);
                if let Some(g) = m.next_sibling() {
                    g.set_visible(e.is_dir);
                }
            }
            li.set_accessible_label(&e.name);
            if let Some(h) = tab.fill_icon(&ic, &e, icon_px(&view_of(&tab.dir()))) {
                ts.borrow_mut().entry(li.clone()).or_default().push(h);
            }
        });
        let ts = tasks.clone();
        f.connect_unbind(move |_, o| drop_tasks(&ts, o));
        f
    }
    fn columns(self: &Rc<Self>, w: &Rc<Win>, cv: &gtk::ColumnView, v: &View, tasks: &Tasks) {
        let recent = system::is_recent(&self.dir());
        let head = move |id: &str| match id {
            "end" => "",
            "modified" if recent => tr("used"),
            _ => tr(id),
        };
        let timed = config::get(|c| c.times);
        self.timed.set(timed);
        let add = |id: &str, f: gtk::SignalListItemFactory, width: i32| {
            let c = gtk::ColumnViewColumn::new(Some(head(id)), Some(f));
            c.set_id(Some(id));
            c.set_resizable(true);
            if id == "name" {
                c.set_expand(true);
            } else if id == "end" {
                c.set_fixed_width(width);
                c.set_resizable(false);
            } else {
                let w = config::get(|c| c.widths.get(&width_key(id, timed)).copied()).unwrap_or(width);
                self.widths.borrow_mut().insert(id.into(), w as f64);
                c.set_fixed_width(scaled(w as f64, self.percent.get()));
            }
            if id != "details" && id != "end" {
                // only marks the column as sortable; the sorting itself is in files.rs
                c.set_sorter(Some(&gtk::CustomSorter::new(|_, _| gtk::Ordering::Equal)));
            }
            let m = gio::Menu::new();
            for k in config::column_order(&config::get(|c| c.column_order.clone())).into_iter().filter(|k| *k != "name") {
                m.append(Some(head(k)), Some(&format!("win.col-{k}")));
            }
            let t = gio::Menu::new();
            t.append(Some(tr("s_times")), Some("win.col-times"));
            m.append_section(None, &t);
            c.set_header_menu(Some(&m));
            cv.append_column(&c);
            c
        };
        let mut cols = vec![];
        let long = config::get(|c| matches!(c.date.as_str(), "long" | "rel"));
        for id in config::column_order(&config::get(|c| c.column_order.clone())) {
            let width = match id {
                "name" => {
                    cols.push(add("name", self.factory(w, v, tasks), 0));
                    continue;
                }
                _ if is_time(id) => 128 + if timed { 42 } else { 0 } + if long && timed { 30 } else { 0 },
                "type" => 132,
                "tags" => 150,
                "details" => 180,
                "location" => 240,
                "owner" | "permissions" => 110,
                _ => 98,
            };
            if !config::get(|c| c.column(id)) || self.half.get() && !matches!(id, "modified" | "created" | "size" | "extension") {
                continue;
            }
            let f = gtk::SignalListItemFactory::new();
            let (tab, win) = (self.clone(), w.clone());
            f.connect_setup(move |_, o| {
                let li = o.downcast_ref::<gtk::ListItem>().unwrap();
                let c = css(hbox(0), "cell");
                c.append(&name_label(""));
                li.set_child(Some(&c));
                tab.wire(&win, &c, li);
            });
            let ts = tasks.clone();
            f.connect_bind(move |_, o| {
                let li = o.downcast_ref::<gtk::ListItem>().unwrap();
                let e = entry(&li.item().unwrap());
                let l = li.child().unwrap().first_child().and_downcast::<gtk::Label>().unwrap();
                let (style, hidden) = config::get(|c| (c.date.clone(), c.hidden));
                l.set_text(&match id {
                    "modified" if e.when() != 0 => format::date(e.when(), &style, timed),
                    "created" if e.more.created != 0 => format::date(e.more.created, &style, timed),
                    "accessed" if e.more.accessed != 0 => format::date(e.more.accessed, &style, timed),
                    "extension" if !e.is_dir => e.ext().to_uppercase(),
                    "location" => e.path.parent().map_or(String::new(), system::shown),
                    "tags" => crate::tags::words(&e.tags),
                    "owner" if e.more.mode != 0 => system::owner(e.more.uid),
                    "permissions" if e.more.mode != 0 => format::ltr(&format::mode(e.more.mode)),
                    "type" => tr(e.kind()).into(),
                    "size" if !e.is_dir => format::size(e.size),
                    _ => String::new(),
                });
                let lazy = (id == "size" && e.is_dir) || (id == "details" && !e.is_dir);
                if lazy {
                    let l = l.downgrade();
                    let h = glib::spawn_future_local(async move {
                        let t = if id == "size" {
                            crate::pool::run(move || files::count(&e.path, hidden)).await.flatten().map(|n| count("item1", "items", n))
                        } else {
                            crate::pool::run(move || crate::facts::read(&e)).await.flatten().map(|f| f.text())
                        };
                        if let (Some(t), Some(l)) = (t, l.upgrade()) {
                            l.set_text(&t);
                        }
                    });
                    ts.borrow_mut().entry(li.clone()).or_default().push(h);
                }
            });
            let ts = tasks.clone();
            f.connect_unbind(move |_, o| drop_tasks(&ts, o));
            cols.push(add(id, f, width));
        }
        // room for the button that lies over the end of the headings
        let blank = gtk::SignalListItemFactory::new();
        blank.connect_setup(|_, o| o.downcast_ref::<gtk::ListItem>().unwrap().set_child(Some(&hbox(0))));
        add("end", blank, 40);
        let n = cols.len();
        let wait = Rc::new(Cell::new(false));
        cv.columns().connect_items_changed(move |l, _, _, _| {
            // a dragged column is taken out and put in again
            if wait.replace(true) {
                return;
            }
            let (l, wait) = (l.downgrade(), wait.clone());
            glib::idle_add_local_once(move || {
                wait.set(false);
                let Some(l) = l.upgrade() else { return };
                let now: Vec<String> = (0..l.n_items()).filter_map(|i| l.item(i).and_downcast::<gtk::ColumnViewColumn>()?.id()).map(|s| s.to_string()).filter(|s| s != "end").collect();
                let all = config::column_order(&config::get(|c| c.column_order.clone()));
                let new = config::reorder(&all, &now);
                if now.len() == n && new != all {
                    config::set(|c| c.column_order = new);
                }
            });
        });
        if let Some(c) = cols.iter().find(|c| c.id().as_deref() == Some(&v.sort)) {
            cv.sort_by_column(Some(c), if v.desc { gtk::SortType::Descending } else { gtk::SortType::Ascending });
        }
        let (t, win) = (self.clone(), w.clone());
        cv.sorter().unwrap().connect_changed(move |s, _| {
            let s = s.downcast_ref::<gtk::ColumnViewSorter>().unwrap();
            let Some(id) = s.primary_sort_column().and_then(|c| c.id()) else { return };
            let desc = s.primary_sort_order() == gtk::SortType::Descending;
            let d = t.dir();
            let v = view_of(&d);
            if v.sort != id.as_str() || v.desc != desc {
                set_view(&d, |v| (v.sort, v.desc) = (id.to_string(), desc));
                t.show(&win);
            }
        });
    }
    pub fn save_widths(&self) {
        // kept as they are at 100%
        self.learn_widths(self.percent.get());
        let w: Vec<_> = self.widths.borrow().iter().map(|(k, w)| (width_key(k, self.timed.get()), w.round() as i32)).collect();
        if !w.is_empty() {
            config::set(|c| c.widths.extend(w));
        }
    }
    pub fn redraw(&self) {
        icons::reset();
        self.icons.borrow().iter().filter_map(|i| i.upgrade()).for_each(|i| i.queue_draw());
        if let Some(s) = self.strip() {
            s.redraw();
        }
    }
}
fn is_time(id: &str) -> bool {
    matches!(id, "modified" | "created" | "accessed")
}
/// Dates with the hour are wider, and the user sets each width by itself.
fn width_key(id: &str, timed: bool) -> String {
    if timed && is_time(id) { format!("{id}+") } else { id.into() }
}
/// The columns with a check box each. Stays open, and the table follows.
fn choose_columns(w: &Rc<Win>, at: &gtk::Button) {
    let p = gtk::Popover::new();
    p.set_has_arrow(false);
    p.set_parent(at);
    p.set_halign(gtk::Align::End);
    let b = css(vbox(0), "colpick");
    b.append(&css(label(tr("columns")), "bold"));
    let recent = w.in_recent();
    let row = |t: &str, on: bool, set: Box<dyn Fn(&mut config::Config, bool)>| {
        let c = gtk::CheckButton::with_label(t);
        c.set_active(on);
        let w = w.clone();
        c.connect_toggled(move |c| {
            w.all().iter().for_each(|t| t.save_widths());
            config::set(|x| set(x, c.is_active()));
            w.columns_changed();
        });
        b.append(&c);
    };
    let (order, c) = config::get(|c| (config::column_order(&c.column_order), c.clone()));
    for k in order.into_iter().filter(|k| *k != "name") {
        row(tr(if recent && k == "modified" { "used" } else { k }), c.column(k), Box::new(move |c, v| { c.columns.insert(k.into(), v); }));
    }
    b.append(&sep("hsep"));
    row(tr("s_times"), c.times, Box::new(|c, v| c.times = v));
    let n = css(wrap_label(tr("cols_note")), "dim small");
    n.set_max_width_chars(30);
    b.append(&n);
    p.set_child(Some(&b));
    p.connect_closed(|p| {
        let p = p.clone();
        glib::idle_add_local_once(move || p.unparent());
    });
    p.popup();
}
pub fn drop_tasks(ts: &Tasks, o: &glib::Object) {
    if let Some(v) = ts.borrow_mut().remove(o.downcast_ref::<gtk::ListItem>().unwrap()) {
        v.into_iter().for_each(|h| h.abort());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn text_follows_the_size() {
        let p = |view: &str, zoom| text_percent(&View { view: view.into(), zoom, ..View::default() });
        assert_eq!((p("details", 64), p("list", 64), p("icons", 64), p("icons", 110)), (100, 100, 100, 100));
        for v in ["details", "list", "icons", "columns"] {
            let all: Vec<i32> = (40..=160).map(|z| p(v, z)).collect();
            assert!(all.windows(2).all(|w| w[0] <= w[1]), "{v} never jumps back");
            assert!(*all.first().unwrap() >= 80 && *all.last().unwrap() <= 180 && all.iter().all(|x| (80..=180).contains(x) && x % 5 == 0));
        }
    }
    fn list(v: &[(u32, u64)]) -> Vec<Entry> {
        v.iter().map(|(n, size)| Entry { size: *size, ..Entry::new(format!("/none/{n}").into()) }).collect()
    }
    fn apply(old: &[Entry], new: &[Entry]) -> Vec<(PathBuf, u64)> {
        let mut l = old.to_vec();
        for (at, gone, come) in changes(old, new).into_iter().rev() {
            l.splice(at..at + gone, new[come].to_vec());
        }
        l.into_iter().map(|e| (e.path, e.size)).collect()
    }
    #[test]
    fn only_what_differs_is_replaced() {
        let old = list(&(0..100).map(|n| (n, 0)).collect::<Vec<_>>());
        // two folders at the top were read, a file far below is gone
        let new = list(&(0..100).filter(|n| *n != 80).map(|n| (n, (n < 2) as u64)).collect::<Vec<_>>());
        assert_eq!(changes(&old, &new), [(0, 2, 0..2), (80, 1, 80..80)]);
        // a new name takes a file to another place
        let new = list(&(0..100).filter(|n| *n != 80).chain([80]).map(|n| (n, 0)).collect::<Vec<_>>());
        assert_eq!(changes(&old, &new), [(80, 1, 80..80), (100, 0, 99..100)]);
        assert!(changes(&old, &old).is_empty());
        // whatever happens, the result is the new list
        let x = Cell::new(7u32);
        let next = |n| { x.set(x.get().wrapping_mul(1103515245).wrapping_add(12345)); (x.get() >> 16) % n };
        let some = || {
            let mut v: Vec<(u32, u64)> = (0..14).filter(|_| next(4) > 0).map(|n| (n, next(3) as u64 / 2)).collect();
            let n = v.len() as u32;
            (0..next(4)).for_each(|_| if n > 1 { v.swap(next(n) as usize, next(n) as usize) });
            list(&v)
        };
        for _ in 0..400 {
            let (a, b) = (some(), some());
            assert_eq!(apply(&a, &b), b.into_iter().map(|e| (e.path, e.size)).collect::<Vec<_>>());
        }
    }
    #[test]
    fn the_next_file_takes_over_and_the_list_stays() {
        let v: Vec<PathBuf> = (0..100).map(|n| format!("{n:02}").into()).collect();
        let without = |gone: &[usize]| {
            let left: Vec<&PathBuf> = v.iter().enumerate().filter(|(i, _)| !gone.contains(i)).map(|x| x.1).collect();
            let at = |p: &PathBuf| left.iter().position(|x| *x == p);
            (neighbor(&v, &gone.iter().map(|i| v[*i].clone()).collect(), at).map(|i| left[i].to_str().unwrap().to_string()), place_after(&v, 1500., 3000., at))
        };
        assert_eq!(without(&[60]), (Some("61".into()), 1500.));
        assert_eq!(without(&[60, 62]), (Some("63".into()), 1500.));
        assert_eq!(without(&[98, 99]), (Some("97".into()), 1500.));
        assert_eq!(without(&[0, 1]), (Some("02".into()), 1440.), "what went above moves it up");
        assert_eq!(without(&(0..100).collect::<Vec<_>>()).0, None);
    }
}
