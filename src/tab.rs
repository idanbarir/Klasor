//! One tab: its folder, history, selection and the view of its files.

use crate::config::{self, View};
use crate::files::{self, Entry, Loaded, Stop};
use crate::i18n::{count, tr};
use crate::icons::FileIcon;
use crate::ui::*;
use crate::window::Win;
use crate::{format, icons, system, thumbs};
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq)]
pub enum State {
    Loading,
    Ready,
    Denied,
    Gone,
}
pub struct Tab {
    pub root: gtk::Overlay,
    scroll: gtk::ScrolledWindow,
    empty: gtk::Box,
    pub hist: RefCell<Vec<PathBuf>>,
    pub at: Cell<usize>,
    pub query: RefCell<String>,
    all: RefCell<Vec<Entry>>,
    store: gio::ListStore,
    pub sel: gtk::MultiSelection,
    pub state: Cell<State>,
    stop: RefCell<Stop>,
    monitor: RefCell<Option<gio::FileMonitor>>,
    again: Cell<bool>,
    icons: RefCell<Vec<glib::WeakRef<FileIcon>>>,
    typed: RefCell<(String, i64)>,
}

/// How a folder is shown: its own memory, or the defaults.
pub fn view_of(p: &Path) -> View {
    config::get(|c| {
        let key = if c.per_folder { p.to_string_lossy().into_owned() } else { "*".into() };
        if let Some(v) = c.views.get(&key) {
            return v.clone();
        }
        let pics = c.per_folder && system::special("pictures").is_some_and(|d| p.starts_with(d));
        View { view: if pics { "icons".into() } else { c.default_view.clone() }, zoom: if pics { 110 } else { 64 }, ..View::default() }
    })
}
pub fn set_view(p: &Path, f: impl FnOnce(&mut View)) {
    let mut v = view_of(p);
    f(&mut v);
    config::set(|c| {
        if c.views.len() > 500 {
            let k = c.views.keys().next().cloned().unwrap();
            c.views.remove(&k);
        }
        c.views.insert(if c.per_folder { p.to_string_lossy().into_owned() } else { "*".into() }, v);
    });
}

fn entry(o: &glib::Object) -> Entry {
    o.downcast_ref::<glib::BoxedAnyObject>().unwrap().borrow::<Entry>().clone()
}
fn icon_px(v: &View) -> i32 {
    if v.view == "icons" { v.zoom } else { (v.zoom as f64 * 0.4 + 2.).round() as i32 }
}

type Tasks = Rc<RefCell<HashMap<gtk::ListItem, Vec<glib::JoinHandle<()>>>>>;

impl Tab {
    pub fn new(p: PathBuf) -> Rc<Tab> {
        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let scroll = css(gtk::ScrolledWindow::new(), "files");
        scroll.set_vexpand(true);
        scroll.set_hexpand(true);
        let root = gtk::Overlay::new();
        root.set_child(Some(&scroll));
        let empty = vbox(4);
        empty.set_can_target(false);
        empty.set_halign(gtk::Align::Center);
        empty.set_valign(gtk::Align::Start);
        empty.set_margin_top(110);
        root.add_overlay(&empty);
        Rc::new(Tab {
            root,
            scroll,
            empty,
            hist: RefCell::new(vec![p]),
            at: Cell::new(0),
            query: RefCell::default(),
            all: RefCell::default(),
            sel: gtk::MultiSelection::new(Some(store.clone())),
            store,
            state: Cell::new(State::Loading),
            stop: RefCell::default(),
            monitor: RefCell::default(),
            again: Cell::new(false),
            icons: RefCell::default(),
            typed: RefCell::default(),
        })
    }
    pub fn dir(&self) -> PathBuf {
        self.hist.borrow()[self.at.get()].clone()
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
        let hidden = config::get(|c| c.hidden);
        self.state.set(State::Loading);
        let (tab, win, my) = (self.clone(), w.clone(), stop.clone());
        if q.is_empty() {
            let (tx, rx) = async_channel::unbounded();
            let d = dir.clone();
            std::thread::spawn(move || files::load(&d, &stop, |l| { let _ = tx.send_blocking(l); }));
            glib::spawn_future_local(async move {
                while let Ok(l) = rx.recv().await {
                    if my.load(Ordering::Relaxed) {
                        return;
                    }
                    let (v, s) = match l {
                        Loaded::Names(v) => (v, State::Loading),
                        Loaded::Full(v) => (v, State::Ready),
                        Loaded::Denied => (vec![], State::Denied),
                        Loaded::Gone => (vec![], State::Gone),
                    };
                    tab.all.replace(v);
                    tab.state.set(s);
                    tab.show(&win);
                    if let Some(p) = &select {
                        tab.reveal(p);
                    }
                }
            });
            self.watch(w, &dir);
        } else {
            self.monitor.take();
            self.all.borrow_mut().clear();
            let (tx, rx) = async_channel::unbounded();
            std::thread::spawn(move || files::search(&dir, &q, hidden, &stop, |b| { let _ = tx.send_blocking(b); }));
            glib::spawn_future_local(async move {
                tab.show(&win);
                while let Ok(b) = rx.recv().await {
                    if my.load(Ordering::Relaxed) {
                        return;
                    }
                    tab.all.borrow_mut().extend(b);
                    tab.show(&win);
                }
                if !my.load(Ordering::Relaxed) {
                    tab.state.set(State::Ready);
                    tab.show(&win);
                }
            });
        }
    }
    /// Follows changes made by other programs.
    fn watch(self: &Rc<Self>, w: &Rc<Win>, dir: &Path) {
        let m = gio::File::for_path(dir).monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE).ok();
        if let Some(m) = &m {
            let (tab, win) = (Rc::downgrade(self), Rc::downgrade(w));
            m.connect_changed(move |_, _, _, _| {
                let (Some(tab), win) = (tab.upgrade(), win.clone()) else { return };
                if tab.again.replace(true) {
                    return;
                }
                let tab = Rc::downgrade(&tab);
                glib::timeout_add_local_once(std::time::Duration::from_millis(350), move || {
                    if let (Some(t), Some(w)) = (tab.upgrade(), win.upgrade()) {
                        t.again.set(false);
                        t.load(&w, None);
                    }
                });
            });
        }
        self.monitor.replace(m);
    }
    pub fn close(&self) {
        self.stop.borrow().store(true, Ordering::Relaxed);
        self.monitor.take();
    }

    /// Filters, sorts and shows what was read. Only the part of the list
    /// that differs is replaced, so scrolling and selection stay put.
    pub fn show(self: &Rc<Self>, w: &Rc<Win>) {
        let v = view_of(&self.dir());
        let (hidden, first) = config::get(|c| (c.hidden, c.dirs_first));
        let mut l: Vec<Entry> = self.all.borrow().iter().filter(|e| hidden || !e.hidden()).cloned().collect();
        files::sort(&mut l, &v.sort, v.desc, first);
        let n = self.store.n_items() as usize;
        let same = |i: usize, e: &Entry| self.store.item(i as u32).is_some_and(|o| o.downcast_ref::<glib::BoxedAnyObject>().unwrap().borrow::<Entry>().same(e));
        let pre = l.iter().take(n).enumerate().take_while(|(i, e)| same(*i, e)).count();
        let post = l[pre..].iter().rev().take(n - pre).enumerate().take_while(|(i, e)| same(n - 1 - i, e)).count();
        if pre + post < n || pre + post < l.len() {
            let keep: HashSet<PathBuf> = self.selected().into_iter().map(|e| e.path).collect();
            let new: Vec<_> = l[pre..l.len() - post].iter().map(|e| glib::BoxedAnyObject::new(e.clone())).collect();
            self.store.splice(pre as u32, (n - pre - post) as u32, &new);
            if !keep.is_empty() {
                let (s, m) = (gtk::Bitset::new_empty(), gtk::Bitset::new_range(0, l.len() as u32));
                l.iter().enumerate().filter(|(_, e)| keep.contains(&e.path)).for_each(|(i, _)| { s.add(i as u32); });
                self.sel.set_selection(&s, &m);
            }
        }
        self.message(l.is_empty());
        w.tab_changed(self);
    }
    fn message(&self, none: bool) {
        clear(&self.empty);
        let busy = self.state.get() == State::Loading;
        let search = !self.query.borrow().trim().is_empty();
        let (a, b) = match self.state.get() {
            _ if !none => return,
            State::Denied => (tr("denied"), ""),
            State::Gone => (tr("gone"), ""),
            _ if search && busy => (tr("searching"), ""),
            _ if busy => return,
            _ if search => (tr("no_results"), tr("no_results_sub")),
            _ => (tr("empty"), ""),
        };
        self.empty.append(&css(gtk::Label::new(Some(a)), "title"));
        if !b.is_empty() {
            self.empty.append(&css(gtk::Label::new(Some(b)), "dim"));
        }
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
        }
    }
    fn go_to(&self, i: u32) {
        let f = gtk::ListScrollFlags::SELECT | gtk::ListScrollFlags::FOCUS;
        let c = self.scroll.child();
        if let Some(v) = c.and_downcast_ref::<gtk::ColumnView>() {
            v.scroll_to(i, None, f, None);
        } else if let Some(v) = c.and_downcast_ref::<gtk::GridView>() {
            v.scroll_to(i, f, None);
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
        let rep = t.0.chars().all(|x| Some(x) == t.0.chars().next()) && t.0.chars().count() > 1;
        let find = |q: &str, from: u32| (0..n).map(|i| (i + from) % n).find(|i| self.item(*i).is_some_and(|e| e.name.to_lowercase().starts_with(q)));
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
    }

    /// Builds the view the folder asks for.
    pub fn build(self: &Rc<Self>, w: &Rc<Win>) {
        let v = view_of(&self.dir());
        self.icons.borrow_mut().clear();
        let single = config::get(|c| c.click == "single");
        let tasks: Tasks = Rc::default();
        let act = {
            let (t, w) = (self.clone(), w.clone());
            move |i: u32| {
                if let Some(e) = t.item(i) {
                    w.open_entry(&e);
                }
            }
        };
        let child: gtk::Widget = if v.view == "details" {
            let cv = gtk::ColumnView::new(Some(self.sel.clone()));
            cv.set_single_click_activate(single);
            cv.set_enable_rubberband(true);
            cv.connect_activate(move |_, i| act(i));
            self.columns(w, &cv, &v, &tasks);
            cv.upcast()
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
        // files can be dragged out to other programs, always as a copy
        let d = gtk::DragSource::new();
        d.set_actions(gdk::DragAction::COPY);
        // Dragging starts on the icon or the name, or anywhere on a file that
        // is already marked. Elsewhere, pulling draws a selection frame.
        let holds = {
            let (t, l, c) = (self.clone(), li.downgrade(), cell.downgrade());
            move |x: f64, y: f64| {
                let (Some(l), Some(c)) = (l.upgrade(), c.upgrade()) else { return false };
                let hit = c.pick(x, y, gtk::PickFlags::DEFAULT);
                let named = c.has_css_class("tile") || c.has_css_class("lrow") || c.has_css_class("namecell");
                t.sel.is_selected(l.position()) || named && hit.is_some_and(|h| h.is::<FileIcon>() || h.is::<gtk::Label>())
            }
        };
        let press = gtk::GestureClick::new();
        press.set_propagation_phase(gtk::PropagationPhase::Capture);
        let (t, h) = (self.clone(), holds.clone());
        press.connect_pressed(move |_, _, x, y| {
            if h(x, y) {
                t.frame(false);
                let t = t.clone();
                glib::idle_add_local_once(move || t.frame(true));
            }
        });
        cell.add_controller(press);
        let (t, l) = (self.clone(), li.downgrade());
        d.connect_prepare(move |_, x, y| {
            if !holds(x, y) {
                return None;
            }
            let i = l.upgrade()?.position();
            if !t.sel.is_selected(i) {
                t.sel.select_item(i, true);
            }
            let p: Vec<_> = t.selected().into_iter().map(|e| e.path).collect();
            Some(system::file_list(&p))
        });
        let l = li.downgrade();
        d.connect_drag_begin(move |d, _| {
            if let Some(c) = l.upgrade().and_then(|l| l.child()).and_then(|c| c.first_child()) {
                d.set_icon(Some(&gtk::WidgetPaintable::new(Some(&c))), 12, 12);
            }
        });
        cell.add_controller(d);
    }
    fn fill_icon(&self, ic: &FileIcon, e: &Entry, px: i32) -> Option<glib::JoinHandle<()>> {
        ic.set_size(px);
        if e.is_dir {
            ic.set_dir();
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
                css(hbox(10), if kind == "list" { "lrow" } else { "namecell" })
            };
            c.append(&ic);
            let texts = vbox(0);
            texts.set_valign(if kind == "icons" { gtk::Align::Start } else { gtk::Align::Center });
            texts.set_hexpand(true);
            texts.append(&name);
            texts.append(&sub);
            c.append(&texts);
            if kind == "list" {
                c.set_size_request(230, -1);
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
            tab.wire(&win, &c, li);
        });
        let (tab, ts) = (self.clone(), tasks.clone());
        f.connect_bind(move |_, o| {
            let li = o.downcast_ref::<gtk::ListItem>().unwrap();
            let e = entry(&li.item().unwrap());
            let c = li.child().unwrap();
            let ic = c.first_child().and_downcast::<FileIcon>().unwrap();
            let texts = ic.next_sibling().unwrap();
            let name = texts.first_child().and_downcast::<gtk::Label>().unwrap();
            let sub = name.next_sibling().and_downcast::<gtk::Label>().unwrap();
            name.set_text(&format::name(&e.name, e.is_dir, config::get(|c| c.ext)));
            sub.set_visible(e.found_in.is_some());
            sub.set_text(e.found_in.as_deref().unwrap_or(""));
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
        let add = |id: &str, f: gtk::SignalListItemFactory, width: i32| {
            let c = gtk::ColumnViewColumn::new(Some(tr(id)), Some(f));
            c.set_id(Some(id));
            c.set_resizable(true);
            if id == "name" {
                c.set_expand(true);
            } else {
                c.set_fixed_width(config::get(|c| c.widths.get(id).copied()).unwrap_or(width));
            }
            if id != "details" {
                // only marks the column as sortable; the sorting itself is in files.rs
                c.set_sorter(Some(&gtk::CustomSorter::new(|_, _| gtk::Ordering::Equal)));
            }
            let (m, win) = (gio::Menu::new(), w.clone());
            for k in ["modified", "type", "size", "details"] {
                m.append(Some(tr(k)), Some(&format!("win.col-{k}")));
            }
            let _ = win;
            c.set_header_menu(Some(&m));
            cv.append_column(&c);
            c
        };
        let mut cols = vec![add("name", self.factory(w, v, tasks), 0)];
        for (id, width) in [("modified", 128), ("type", 132), ("size", 98), ("details", 180)] {
            if !config::get(|c| c.column(id)) {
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
                    "modified" if e.mtime != 0 => format::date(e.mtime, &style, false),
                    "type" => tr(if e.is_dir { "k_folder" } else { format::kind(&e.ext()).key }).into(),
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
        let c = self.scroll.child();
        let Some(v) = c.and_downcast_ref::<gtk::ColumnView>() else { return };
        let cols = v.columns();
        let w: Vec<_> = (0..cols.n_items()).filter_map(|i| cols.item(i).and_downcast::<gtk::ColumnViewColumn>()).filter(|c| c.fixed_width() > 0).filter_map(|c| Some((c.id()?.to_string(), c.fixed_width()))).filter(|c| c.0 != "name").collect();
        config::set(|c| c.widths.extend(w));
    }
    pub fn redraw(&self) {
        icons::reset();
        self.icons.borrow().iter().filter_map(|i| i.upgrade()).for_each(|i| i.queue_draw());
    }
}
fn drop_tasks(ts: &Tasks, o: &glib::Object) {
    if let Some(v) = ts.borrow_mut().remove(o.downcast_ref::<gtk::ListItem>().unwrap()) {
        v.into_iter().for_each(|h| h.abort());
    }
}
