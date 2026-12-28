//! The main window: tabs, path bar, toolbar, sidebar, files, info panel.

use crate::config;
use crate::files::Entry;
use crate::i18n::{count, rtl, tr, trn};
use crate::icons::Glyph;
use crate::tab::{lend, lend_none, normal_zoom, set_view, view_of, State, Tab};
use crate::pick::{self, Kind, Pick};
use crate::ui::*;
use crate::ops::Ops;
use crate::{dialogs, format, icons, keys, pack, sidebar, system, tagging, theme, vault, work};
use gtk::prelude::*;
use gtk::{gdk, gio, glib, pango};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// The widgets, rebuilt as a whole when the language or a setting changes.
pub struct Ui {
    tabs: crate::tabrow::TabRow,
    back: gtk::Button,
    fwd: gtk::Button,
    up: gtk::Button,
    crumbs: gtk::Box,
    search: gtk::Entry,
    act: gtk::Box,
    stack: gtk::Stack,
    pub side: gtk::Box,
    pub side_scroll: gtk::ScrolledWindow,
    sidebar: gtk::Box,
    info: gtk::Box,
    info_scroll: gtk::ScrolledWindow,
    count: gtk::Label,
    free: gtk::Label,
    news: gtk::Label,
    zoom: gtk::Scale,
    toast: gtk::Revealer,
    toast_text: gtk::Label,
    toast_undo: gtk::Button,
    over: gtk::Overlay,
    needs: RefCell<Vec<(gtk::Button, Need)>>,
}
/// When a toolbar button can be pressed.
#[derive(Clone, Copy, PartialEq)]
enum Need {
    Any,
    Paste,
    Undo,
    Full,
}
/// A tab: one list of files, or two side by side.
struct Pair {
    sides: RefCell<Vec<Rc<Tab>>>,
    on: Cell<usize>,
    root: gtk::Paned,
    /// The folder of the side that was closed last.
    was: RefCell<Option<PathBuf>>,
}
impl Pair {
    fn now(&self) -> Rc<Tab> {
        self.sides.borrow()[self.on.get()].clone()
    }
    fn other(&self) -> Option<Rc<Tab>> {
        self.sides.borrow().get(1 - self.on.get()).cloned()
    }
    fn place(&self) {
        self.root.set_start_child(gtk::Widget::NONE);
        self.root.set_end_child(gtk::Widget::NONE);
        let s = self.sides.borrow();
        self.root.set_start_child(Some(&s[0].pane));
        self.root.set_end_child(s.get(1).map(|t| &t.pane));
        s.iter().for_each(|t| t.half.set(s.len() > 1));
    }
}
pub struct Win {
    pub window: gtk::ApplicationWindow,
    /// Set in a window that is there to choose files for something.
    pub pick: Option<Pick>,
    ui: RefCell<Option<Rc<Ui>>>,
    tabs: RefCell<Vec<Rc<Pair>>>,
    on: Cell<usize>,
    closed: RefCell<Vec<PathBuf>>,
    toasts: Cell<u32>,
    info_stop: RefCell<Arc<AtomicBool>>,
    info_wait: Cell<bool>,
    quiet: Cell<bool>,
    /// 0: all labels, 1: only the main ones, 2: none.
    narrow: Cell<u8>,
    pub jobs: gtk::Box,
    closing: Cell<bool>,
    fine: Cell<Option<f64>>,
    tabs_wait: Cell<bool>,
}

pub async fn space(p: PathBuf) -> Option<(u64, u64)> {
    let i = gio::File::for_path(p).query_filesystem_info_future("filesystem::free,filesystem::size", glib::Priority::DEFAULT).await.ok()?;
    let (f, s) = (i.attribute_uint64("filesystem::free"), i.attribute_uint64("filesystem::size"));
    (s > 0).then_some((f, s))
}
/// The tabs of last time that still exist, and which of them was in front.
fn last_tabs() -> (Vec<(PathBuf, Option<PathBuf>)>, usize) {
    let (on, all, front, beside) = config::get(|c| (c.keep_tabs, c.tabs.clone(), c.tab, c.beside.clone()));
    if !on {
        return (vec![], 0);
    }
    let (tx, rx) = std::sync::mpsc::channel();
    for (i, p) in all.iter().cloned().enumerate() {
        let tx = tx.clone();
        std::thread::spawn(move || tx.send((i, p.is_dir() || system::is_list(&p) || pack::split(&p).is_some())));
    }
    drop(tx);
    // a drive that does not answer must not hold the window back; its tab
    // stays and loads when it can
    let mut there = vec![true; all.len()];
    let end = std::time::Instant::now() + std::time::Duration::from_millis(400);
    while let Ok((i, ok)) = rx.recv_timeout(end.saturating_duration_since(std::time::Instant::now())) {
        there[i] = ok;
    }
    let beside = beside.into_iter().chain(std::iter::repeat(None));
    still_there(all.into_iter().zip(beside).collect(), front, &there)
}
fn still_there<T>(all: Vec<T>, front: usize, there: &[bool]) -> (Vec<T>, usize) {
    let before = there.iter().take(front).filter(|t| **t).count();
    let left: Vec<_> = all.into_iter().zip(there).filter(|(_, t)| **t).map(|(p, _)| p).collect();
    let on = before.min(left.len().saturating_sub(1));
    (left, on)
}
/// The columns that can be switched on and off, and the hour in their dates.
fn col_actions() -> impl Iterator<Item = &'static str> {
    config::COLUMNS.iter().copied().skip(1).chain(["times"])
}
fn col_on(k: &str) -> bool {
    config::get(|c| if k == "times" { c.times } else { c.column(k) })
}
/// Tabs share the row; with very many of them it scrolls.
fn tab_width(window: i32, tabs: usize) -> i32 {
    ((window - 190) / tabs.max(1) as i32 - 36).clamp(90, 176)
}
/// `few`: the short toolbar of a window for choosing.
fn slimness(w: i32, few: bool) -> u8 {
    let w = if few { w + 560 } else { w };
    if w < 1180 { 2 } else if w < 1450 { 1 } else { 0 }
}
thread_local!(static CSS: gtk::CssProvider = gtk::CssProvider::new());
fn load_css() {
    icons::reset();
    if let Some(s) = gtk::Settings::default() {
        // the look is Klasor's own, on every desktop
        s.set_gtk_theme_name(Some("Default"));
        s.set_gtk_application_prefer_dark_theme(theme::dark());
    }
    CSS.with(|p| p.load_from_string(&theme::css()));
}
pub fn init(d: &gdk::Display) {
    CSS.with(|p| gtk::style_context_add_provider_for_display(d, p, gtk::STYLE_PROVIDER_PRIORITY_USER + 1));
    restyle();
}
/// Language and colours as the settings have them now.
pub fn restyle() {
    crate::i18n::set(&config::get(|c| c.lang.clone()));
    load_css();
}

impl Win {
    /// With `asked`, a folder is about to be shown in it.
    pub fn new(app: &gtk::Application, reopen: bool, asked: bool) -> Rc<Win> {
        let w = Self::make(app, None);
        let (last, on) = if reopen { last_tabs() } else { (vec![], 0) };
        for (p, beside) in last {
            w.new_tab(p, false);
            if let Some(b) = beside {
                let p = w.tabs.borrow().last().unwrap().clone();
                w.add_side(&p, b);
                p.on.set(0);
            }
        }
        if !w.tabs.borrow().is_empty() {
            // also for the first tab, which was shown before its other side came
            w.on.set(on);
            w.show_tab();
        }
        if !asked {
            w.ensure_tab();
        }
        w
    }
    /// A newer version came out, or is not to be mentioned any more.
    pub fn news_changed(&self) {
        let (l, v) = (self.ui().news.clone(), crate::news::known());
        l.set_visible(v.is_some());
        l.set_text(&trn("nw_out", v.unwrap_or_default()));
    }
    pub fn picker(app: &gtk::Application, p: Pick, start: PathBuf) -> Rc<Win> {
        let w = Self::make(app, Some(p));
        w.new_tab(start, true);
        w
    }
    pub fn ensure_tab(self: &Rc<Self>) {
        if self.tabs.borrow().is_empty() {
            self.new_tab(glib::home_dir(), true);
        }
    }
    fn make(app: &gtk::Application, pick: Option<Pick>) -> Rc<Win> {
        let window = css(gtk::ApplicationWindow::new(app), "klasor");
        let ((a, b), max) = config::get(|c| if pick.is_some() { (c.pick_size, false) } else { (c.size, c.maximized) });
        window.set_default_size(a, b);
        window.set_size_request(420, 320);
        if max {
            window.maximize();
        }
        window.set_icon_name(Some("io.github.idanbarir.Klasor"));
        let few = pick.is_some();
        let w = Rc::new(Win {
            window,
            pick,
            ui: RefCell::default(),
            tabs: RefCell::default(),
            on: Cell::new(0),
            closed: RefCell::default(),
            toasts: Cell::new(0),
            info_stop: RefCell::default(),
            info_wait: Cell::new(false),
            quiet: Cell::new(false),
            narrow: Cell::new(slimness(a, few)),
            jobs: css(vbox(10), "jobs"),
            closing: Cell::new(false),
            fine: Cell::new(None),
            tabs_wait: Cell::new(false),
        });
        w.actions();
        w.keys();
        w.build();
        w.jobs.set_halign(gtk::Align::End);
        w.jobs.set_valign(gtk::Align::End);
        w.jobs.set_margin_bottom(46);
        w.jobs.set_margin_end(16);
        w.jobs.set_visible(false);
        w.ui().over.add_overlay(&w.jobs);
        let me = Rc::downgrade(&w);
        WidgetExt::display(&w.window).clipboard().connect_changed(move |c| {
            if let Some(w) = me.upgrade() {
                work::clipboard_changed(&w, c);
            }
        });
        let me = w.clone();
        w.window.connect_close_request(move |x| {
            if let Some(p) = &me.pick {
                config::set(|c| c.pick_size = (x.width(), x.height()));
                me.all().iter().for_each(|t| t.close());
                me.info_stop.borrow().store(true, Ordering::Relaxed);
                p.end(None);
                return glib::Propagation::Proceed;
            }
            if work::busy() && !me.closing.get() {
                let d = Dialog::ask(&me.window, tr("busy"), tr("busy_note"));
                d.go(tr("busy_wait"), || {});
                let m = me.clone();
                d.button(tr("busy_close"), "", move || {
                    m.closing.set(true);
                    work::stop_all();
                    m.window.close();
                });
                d.window.present();
                return glib::Propagation::Stop;
            }
            me.all().iter().for_each(|t| t.save_widths());
            me.keep_tabs();
            config::set(|c| {
                c.maximized = x.is_maximized();
                if !c.maximized {
                    c.size = (x.width(), x.height());
                }
            });
            me.all().iter().for_each(|t| t.close());
            me.info_stop.borrow().store(true, Ordering::Relaxed);
            glib::Propagation::Proceed
        });
        let me = Rc::downgrade(&w);
        let before = RefCell::new(system::mounts());
        system::watch_mounts(move || {
            if let Some(w) = me.upgrade() {
                // nobody stays in a drive that is gone
                let now = system::mounts();
                for m in before.replace(now.clone()) {
                    if !now.iter().any(|n| n.path == m.path) {
                        w.leave(&m.path);
                    }
                }
                sidebar::fill(&w);
            }
        });
        let me = Rc::downgrade(&w);
        crate::vault::watch(&w);
        system::watch_recent(move || {
            if let Some(w) = me.upgrade() {
                w.all().iter().filter(|t| system::is_recent(&t.dir())).for_each(|t| t.load_soon(me.clone()));
            }
        });
        let me = Rc::downgrade(&w);
        theme::watch(move || {
            if let Some(w) = me.upgrade() {
                w.apply();
            }
        });
        w
    }
    pub fn ui(&self) -> Rc<Ui> {
        self.ui.borrow().clone().unwrap()
    }
    pub fn tab(&self) -> Rc<Tab> {
        self.pair().now()
    }
    fn pair(&self) -> Rc<Pair> {
        self.tabs.borrow()[self.on.get()].clone()
    }
    /// The other side, when the tab is split.
    pub fn other(&self) -> Option<Rc<Tab>> {
        if self.tabs.borrow().is_empty() { None } else { self.pair().other() }
    }
    /// Every list there is, on both sides.
    pub fn all(&self) -> Vec<Rc<Tab>> {
        self.tabs.borrow().iter().flat_map(|p| p.sides.borrow().clone()).collect()
    }
    pub fn dir(&self) -> PathBuf {
        if self.tabs.borrow().is_empty() { PathBuf::new() } else { self.tab().dir() }
    }

    fn build(self: &Rc<Self>) {
        let dir = if rtl() { gtk::TextDirection::Rtl } else { gtk::TextDirection::Ltr };
        gtk::Widget::set_default_direction(dir);
        self.window.set_direction(dir);
        let old = self.ui.take();
        let me = |f: fn(&Rc<Win>)| {
            let w = self.clone();
            move || f(&w)
        };
        // tabs share the top edge with the window buttons
        let strip = css(hbox(2), "strip");
        strip.append(&gtk::WindowControls::new(gtk::PackType::Start));
        let w = Rc::downgrade(self);
        let tabs = crate::tabrow::TabRow::new(move |i, to| {
            let Some(w) = w.upgrade() else { return };
            w.move_tab(i, to);
            // the tab that was pulled comes to the front, as after a click
            if w.on.get() == to { w.draw_tabs() } else { w.select_tab(to) }
        });
        tabs.set_valign(gtk::Align::End);
        tabs.set_hexpand(false);
        let plus = css(button("plus", None, &format!("{} (Ctrl+T)", tr("new_tab")), me(|w| w.blank_tab())), "plus");
        plus.set_valign(gtk::Align::End);
        // more tabs than fit do not widen the window; the row scrolls
        let row = gtk::ScrolledWindow::new();
        row.set_policy(gtk::PolicyType::External, gtk::PolicyType::Never);
        row.set_propagate_natural_width(true);
        row.set_propagate_natural_height(true);
        row.set_valign(gtk::Align::End);
        let view = gtk::Viewport::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        // closing a tab moves the focus around; the row must not follow it
        view.set_scroll_to_focus(false);
        view.set_child(Some(&tabs));
        row.set_child(Some(&view));
        let z = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        z.set_propagation_phase(gtk::PropagationPhase::Capture);
        let a = row.hadjustment();
        z.connect_scroll(move |z, dx, dy| {
            let d = if dx.abs() > dy.abs() { dx } else if rtl() { -dy } else { dy };
            a.set_value(a.value() + if z.unit() == gdk::ScrollUnit::Surface { d } else { d * 60. });
            glib::Propagation::Stop
        });
        row.add_controller(z);
        strip.append(&row);
        strip.append(&plus);
        strip.append(&spacer());
        let end = gtk::WindowControls::new(gtk::PackType::End);
        end.set_valign(gtk::Align::Center);
        strip.append(&end);
        let handle = gtk::WindowHandle::new();
        handle.set_child(Some(&strip));
        if let Some(p) = &self.pick {
            row.set_visible(false);
            plus.set_visible(false);
            let t = css(name_label(&p.req.title), "picktitle");
            t.set_valign(gtk::Align::Center);
            strip.insert_child_after(&t, strip.first_child().as_ref());
        }
        self.window.set_titlebar(Some(&handle));

        let nav = css(hbox(3), "nav");
        let tip = |k: &str, a: &str| format!("{} ({a})", tr(k));
        let (l, r) = if rtl() { ("fwd", "back") } else { ("back", "fwd") };
        let back = button(l, None, &tip("back", if rtl() { "Alt+→" } else { "Alt+←" }), me(|w| w.step(-1)));
        let fwd = button(r, None, &tip("forward", if rtl() { "Alt+←" } else { "Alt+→" }), me(|w| w.step(1)));
        let up = button("up", None, &tip("up", "Alt+↑"), me(|w| w.up()));
        let crumbs = css(hbox(0), "field");
        crumbs.set_hexpand(true);
        crumbs.set_margin_start(4);
        crumbs.set_margin_end(4);
        let w = self.clone();
        on_click(&crumbs, 1, move |g, _, x, y| {
            // a click on a folder of the path goes there; beside them it is for typing
            let at = g.widget().and_then(|b| b.pick(x, y, gtk::PickFlags::DEFAULT));
            if !at.is_some_and(|a| a.is::<gtk::Button>() || a.ancestor(gtk::Button::static_type()).is_some() || a.is::<gtk::Text>()) {
                w.edit_path();
            }
        });
        let find = css(hbox(2), "field");
        let g = css(Glyph::new("search"), "dim");
        g.set_margin_start(6);
        find.append(&g);
        let search = gtk::Entry::new();
        search.set_has_frame(false);
        search.set_placeholder_text(Some(tr("search")));
        search.set_width_chars(20);
        search.set_max_width_chars(24);
        let w = self.clone();
        search.connect_changed(move |e| w.search(&e.text()));
        find.append(&search);
        let w = self.clone();
        let x = css(button("", None, &format!("{} (Esc)", tr("search_clear")), move || {
            w.ui().search.set_text("");
            w.ui().search.grab_focus();
        }), "clear");
        x.set_child(Some(&Glyph::sized("x", 14)));
        x.set_valign(gtk::Align::Center);
        // keeps its place while hidden, so that the text does not jump
        x.set_opacity(0.);
        x.set_can_target(false);
        x.set_focusable(false);
        find.append(&x);
        search.connect_changed(move |e| {
            let some = !e.text().is_empty();
            x.set_opacity(if some { 1. } else { 0. });
            x.set_can_target(some);
        });
        for x in [&back, &fwd, &up] {
            nav.append(x);
        }
        nav.append(&crumbs);
        nav.append(&find);

        let act = css(hbox(2), "act");

        let side = css(vbox(0), "sidebox");
        let side_scroll = gtk::ScrolledWindow::new();
        side_scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
        side_scroll.set_vexpand(true);
        side_scroll.set_child(Some(&side));
        let foot = css(vbox(0), "sidefoot");
        foot.append(&button("head", Some(tr("new_list")), "", me(|w| dialogs::new_list(w, 0))));
        if self.pick.is_none() && config::get(|c| c.server_button) {
            foot.append(&button("net", Some(tr("sv_button")), "", me(|w| crate::server::dialog(w, ""))));
        }
        let sidebar = css(vbox(0), "side");
        sidebar.set_size_request(config::get(|c| c.side_width), -1);
        sidebar.append(&side_scroll);
        sidebar.append(&foot);
        // names inside want room; the column itself keeps its width
        sidebar.set_hexpand(false);

        let stack = gtk::Stack::new();
        stack.set_hexpand(true);
        let info = css(vbox(2), "info");
        let info_scroll = gtk::ScrolledWindow::new();
        info_scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
        info_scroll.set_size_request(270, -1);
        info_scroll.set_child(Some(&info));
        info_scroll.set_hexpand(false);
        let main = hbox(0);
        main.set_vexpand(true);
        main.append(&sidebar);
        let grip = css(hbox(0), "sidegrip");
        grip.set_cursor_from_name(Some("col-resize"));
        grip.set_tooltip_text(Some(tr("side_width")));
        let g = gtk::GestureDrag::new();
        let (m, w) = (main.clone(), self.clone());
        g.connect_drag_update(move |g, dx, _| {
            let (Some((x, _)), Some(grip)) = (g.start_point(), g.widget()) else { return };
            grip.add_css_class("on");
            // the strip moves along, so the place is taken from the row around it
            let Some(p) = grip.compute_point(&m, &gtk::graphene::Point::new((x + dx) as f32, 0.)) else { return };
            let x = if rtl() { m.width() - p.x() as i32 } else { p.x() as i32 };
            config::with(|c| c.side_width = x.clamp(140, 460));
            w.fit_side();
        });
        g.connect_drag_end(|g, dx, _| {
            if let Some(grip) = g.widget() {
                grip.remove_css_class("on");
            }
            if dx != 0. {
                let now = config::get(|c| c.side_width);
                config::set(|c| c.side_width = now);
            }
        });
        grip.add_controller(g);
        let w = self.clone();
        on_click(&grip, 1, move |_, n, _, _| {
            if n == 2 {
                config::set(|c| c.side_width = config::SIDE_WIDTH);
                w.fit_side();
            }
        });
        main.append(&grip);
        main.append(&stack);
        main.append(&info_scroll);

        let stat = css(hbox(16), "stat small");
        let count = name_label("");
        let free = label("");
        // a newer version is only mentioned here, where it is in nobody's way
        let news = css(label(""), "leads news");
        news.set_cursor_from_name(Some("pointer"));
        let zoom = gtk::Scale::with_range(gtk::Orientation::Horizontal, 40., 160., 1.);
        zoom.set_draw_value(false);
        describe(&zoom, tr("size"));
        let w = self.clone();
        zoom.connect_value_changed(move |z| {
            if !w.quiet.get() {
                let t = w.tab();
                set_view(&t.dir(), |v| v.zoom = z.value() as i32);
                t.set_zoom(&view_of(&t.dir()));
            }
        });
        stat.append(&count);
        stat.append(&spacer());
        if self.pick.is_none() {
            stat.append(&label(&trn("version", crate::version())));
            let w = Rc::downgrade(self);
            on_click(&news, 1, move |_, _, _, _| if let (Some(w), Some(v)) = (w.upgrade(), crate::news::known()) { crate::news::show(&w, &v) });
            stat.append(&news);
        }
        if self.pick.is_none() {
            // how much is left leads to what takes up the rest
            free.add_css_class("leads");
            free.set_tooltip_text(Some(tr("sp_here")));
            free.set_cursor_from_name(Some("pointer"));
            let w = Rc::downgrade(self);
            on_click(&free, 1, move |_, _, _, _| if let Some(w) = w.upgrade() {
                if !w.in_archive() && !w.in_list() {
                    crate::space::open(&w, &w.dir());
                }
            });
        }
        stat.append(&free);
        stat.append(&zoom);

        let all = vbox(0);
        all.append(&nav);
        all.append(&act);
        all.append(&main);
        if let Some(p) = &self.pick {
            if let Some(b) = p.bar.parent().and_downcast::<gtk::Box>() {
                b.remove(&p.bar);
            }
            all.append(&p.bar);
        }
        all.append(&stat);
        let toast = gtk::Revealer::new();
        toast.set_transition_type(gtk::RevealerTransitionType::Crossfade);
        toast.set_halign(gtk::Align::Center);
        toast.set_valign(gtk::Align::End);
        toast.set_margin_bottom(50);
        let toast_text = gtk::Label::new(None);
        toast_text.set_ellipsize(pango::EllipsizeMode::Middle);
        let tb = css(hbox(0), "toast");
        tb.append(&toast_text);
        let w = self.clone();
        let toast_undo = button("", Some(tr("undo")), "", move || {
            w.ui().toast.set_reveal_child(false);
            work::undo(&w)
        });
        toast_undo.set_margin_start(10);
        tb.append(&toast_undo);
        toast.set_can_target(false);
        toast.set_child(Some(&tb));
        let over = gtk::Overlay::new();
        over.set_child(Some(&all));
        over.add_overlay(&toast);

        let ui = Rc::new(Ui { tabs, back, fwd, up, crumbs, search, act, stack, side, side_scroll, sidebar, info, info_scroll, count, free, news, zoom, toast, toast_text, toast_undo, over: over.clone(), needs: RefCell::default() });
        for t in self.tabs.borrow().iter() {
            if let Some(o) = &old {
                o.stack.remove(&t.root);
            }
            ui.stack.add_child(&t.root);
        }
        if let Some(o) = &old {
            o.over.remove_overlay(&self.jobs);
            over.add_overlay(&self.jobs);
        }
        self.ui.replace(Some(ui));
        self.news_changed();
        self.window.set_child(Some(&over));
        sidebar::accept_drops(self);
    }
    /// After any change of settings.
    pub fn apply(self: &Rc<Self>) {
        crate::i18n::set(&config::get(|c| c.lang.clone()));
        load_css();
        self.all().iter().for_each(|t| t.save_widths());
        self.build();
        for t in self.all().iter() {
            t.build(self);
            t.show(self);
            t.redraw();
        }
        self.others_side();
        self.sync_actions();
        self.show_tab();
    }

    fn show_tab(self: &Rc<Self>) {
        let (ui, t) = (self.ui(), self.tab());
        ui.stack.set_visible_child(&self.pair().root);
        self.quiet.set(true);
        ui.search.set_text(&t.query.borrow());
        self.quiet.set(false);
        self.refresh();
        t.focus();
    }
    /// Everything around the file list, for the folder now shown.
    fn refresh(self: &Rc<Self>) {
        let (ui, t) = (self.ui(), self.tab());
        let dir = t.dir();
        self.draw_tabs();
        let p = self.pair();
        for (i, x) in p.sides.borrow().iter().enumerate() {
            x.name_side(p.other().is_some(), i == p.on.get());
        }
        ui.back.set_sensitive(t.at.get() > 0);
        ui.fwd.set_sensitive(t.at.get() + 1 < t.hist.borrow().len());
        ui.up.set_sensitive(dir.parent().is_some() && !system::is_list(&dir));
        self.draw_crumbs(&dir);
        self.window.set_title(Some(&self.pick.as_ref().map_or_else(|| system::title(&dir), |p| p.req.title.clone())));
        self.quiet.set(true);
        ui.zoom.set_value(view_of(&dir).zoom as f64);
        self.quiet.set(false);
        sidebar::fill(self);
        self.draw_actions();
        self.selection_changed();
        if system::is_list(&dir) {
            return ui.free.set_text("");
        }
        let l = ui.free.downgrade();
        glib::spawn_future_local(async move {
            if let (Some((f, _)), Some(l)) = (space(dir).await, l.upgrade()) {
                l.set_text(&trn("free", format::size(f)));
            }
        });
    }
    /// The window for choosing has an info panel of its own mind.
    fn info_on(&self) -> bool {
        let split = self.other().is_some();
        config::get(|c| if self.pick.is_some() { c.pick_info } else if split { c.split_info } else { c.info })
    }
    /// After a change to the sidebar, which tabs take their icons from.
    pub fn side_changed(self: &Rc<Self>) {
        // a colour that the user mixed has to be in the style
        restyle();
        sidebar::fill(self);
        self.draw_tabs();
        self.others_side();
    }
    /// All windows have one sidebar.
    fn others_side(self: &Rc<Self>) {
        for w in crate::windows().iter().filter(|w| !Rc::ptr_eq(w, self)) {
            sidebar::fill(w);
            w.draw_tabs();
        }
    }
    /// The width the user gave the sidebar, as far as the window has room.
    fn fit_side(&self) {
        let info = if self.info_on() { 270 } else { 0 };
        let room = self.window.width() - info - if self.other().is_some() { 420 } else { 300 };
        let want = config::get(|c| c.side_width);
        self.ui().sidebar.set_size_request(if self.window.width() > 0 { want.min(room.max(140)) } else { want }, -1);
    }
    fn draw_tabs(self: &Rc<Self>) {
        let ui = self.ui();
        // it is drawn when the pulled tab has its place
        if ui.tabs.busy() {
            return;
        }
        clear(ui.tabs.upcast_ref());
        self.keep_tabs_soon();
        for (i, t) in self.tabs.borrow().iter().enumerate() {
            let d = t.now().dir();
            let name = t.sides.borrow().iter().map(|t| system::title(&t.dir())).collect::<Vec<_>>();
            let name = if name.len() > 1 { name.iter().map(|n| format::isolate(n)).collect::<Vec<_>>().join(" | ") } else { name.concat() };
            let b = css(hbox(0), "tab");
            let w = self.clone();
            let main = button(system::icon_of(&d), Some(&name), &d.to_string_lossy(), move || w.select_tab(i));
            describe(&main, &name);
            // the icon and colour the folder has in the sidebar
            if let (Some((icon, hue)), Some(h)) = (sidebar::look_of(&d), main.child().and_downcast::<gtk::Box>()) {
                let own = icon.and_then(|i| icons::chosen(&i, 20));
                let plain = own.is_none();
                let g = own.unwrap_or_else(|| Glyph::new(system::icon_of(&d)).upcast());
                match hue {
                    Some(c) => g.add_css_class(&theme::hue(&c)),
                    None if !plain => g.add_css_class("own"),
                    None => {}
                }
                if let Some(old) = h.first_child() {
                    h.remove(&old);
                }
                h.prepend(&g);
            }
            main.set_hexpand(true);
            let wide = tab_width(if self.window.width() > 0 { self.window.width() } else { self.window.default_size().0 }, self.tabs.borrow().len());
            main.set_size_request(wide, -1);
            if let Some(l) = main.child().and_then(|c| c.last_child()).and_downcast::<gtk::Label>() {
                l.set_width_chars(4);
                // no wider than its text, or a Hebrew name would sit at the far end
                l.set_max_width_chars((wide - 48) / 9);
                l.set_halign(gtk::Align::Start);
                l.set_hexpand(true);
            }
            let w = self.clone();
            let x = css(button("", None, &format!("{} (Ctrl+W)", tr("close_tab")), move || w.close_tab(i)), "x");
            x.set_child(Some(&Glyph::sized("x", 14)));
            x.set_valign(gtk::Align::Center);
            b.append(&main);
            b.append(&x);
            if i == self.on.get() {
                b.add_css_class("on");
            }
            // resting on a tab while dragging opens it; dropping puts files there
            let d2 = d.clone();
            work::accept(self, &b, true, move || Some(d2.clone()));
            let m = gtk::DropControllerMotion::new();
            let (w, wait) = (self.clone(), Rc::new(Cell::new(0u32)));
            let w1 = wait.clone();
            m.connect_enter(move |_, _, _| {
                let n = wait.get() + 1;
                wait.set(n);
                let (w, wait) = (w.clone(), wait.clone());
                glib::timeout_add_local_once(std::time::Duration::from_millis(650), move || if wait.get() == n { w.select_tab(i) });
            });
            m.connect_leave(move |_| w1.set(w1.get() + 1));
            b.add_controller(m);
            let w = self.clone();
            on_click(&b, 2, move |_, _, _, _| w.close_tab(i));
            let w = self.clone();
            on_click(&b, 3, move |g, _, x, y| {
                g.set_state(gtk::EventSequenceState::Claimed);
                let many = w.tabs.borrow().len() > 1;
                let go = |f: fn(&Rc<Win>, usize)| {
                    let w = w.clone();
                    move || f(&w, i)
                };
                w.menu_at(&g.widget().unwrap(), x, y, vec![
                    item("copy", tr("dup_tab"), "", go(|w, i| { let p = w.tabs.borrow()[i].now().dir(); w.new_tab(p, true) })),
                    item_if(!w.closed.borrow().is_empty(), "refresh", tr("reopen_tab"), "Ctrl+Shift+T", go(|w, _| w.reopen())),
                    Row::Sep,
                    item_if(many, "x", tr("close_tab"), "Ctrl+W", go(|w, i| w.close_tab(i))),
                    item_if(many, "x", tr("close_others"), "", go(|w, i| w.close_others(i))),
                ]);
            });
            ui.tabs.append(&b);
        }
        // once the row has its new sizes, bring the front tab into view
        let (on, tries) = (ui.tabs.observe_children().item(self.on.get() as u32).and_downcast::<gtk::Widget>(), Cell::new(0));
        let Some(on) = on else { return };
        ui.tabs.add_tick_callback(move |tabs, _| {
            tries.set(tries.get() + 1);
            if on.parent().is_none() || tries.get() > 120 {
                return glib::ControlFlow::Break;
            }
            if on.width() == 0 {
                return glib::ControlFlow::Continue;
            }
            let row = tabs.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>();
            if let (Some(r), Some(row)) = (on.compute_bounds(tabs), row) {
                row.hadjustment().clamp_page(r.x() as f64, (r.x() + r.width()) as f64);
            }
            glib::ControlFlow::Break
        });
    }
    /// Another place for a tab. The one in front stays in front.
    fn move_tab(&self, from: usize, to: usize) {
        let mut all = self.tabs.borrow_mut();
        if from >= all.len() || to >= all.len() {
            return;
        }
        let on = all[self.on.get()].clone();
        let t = all.remove(from);
        all.insert(to, t);
        self.on.set(all.iter().position(|t| Rc::ptr_eq(t, &on)).unwrap());
    }
    /// The tab strip lies outside the window's content, so its menus are
    /// anchored to the top of the content instead.
    fn menu_at(&self, at: &gtk::Widget, x: f64, _y: f64, rows: Vec<Row>) {
        let ui = self.ui();
        let px = at.compute_point(&self.window, &gtk::graphene::Point::new(x as f32, 0.)).map_or(0., |p| p.x() as f64);
        let base = ui.back.parent().unwrap();
        let bx = base.compute_point(&self.window, &gtk::graphene::Point::zero()).map_or(0., |p| p.x() as f64);
        menu(&base, px - bx, 2., rows);
    }
    pub fn chain(p: &Path) -> Vec<PathBuf> {
        let mounts: Vec<PathBuf> = system::mounts().into_iter().map(|m| m.path).collect();
        let mut v = vec![];
        let mut p = Some(p);
        while let Some(x) = p {
            v.push(x.to_path_buf());
            if mounts.iter().any(|m| m == x) || vault::is_top(x) || matches!(system::place_of(x), Some("home" | "recent" | "trash" | "disk")) || system::is_list(x) {
                break;
            }
            p = x.parent();
        }
        v.reverse();
        v
    }
    fn draw_crumbs(self: &Rc<Self>, dir: &Path) {
        let ui = self.ui();
        clear(&ui.crumbs);
        let c = Self::chain(dir);
        let n = c.len();
        for (i, p) in c.into_iter().enumerate() {
            // a deep path keeps its first and last steps
            if n > 6 && i > 0 && i < n - 4 {
                if i == 1 {
                    ui.crumbs.append(&css(label("…"), "dim"));
                }
                continue;
            }
            if i > 0 {
                ui.crumbs.append(&css(Glyph::sized(if rtl() { "back" } else { "fwd" }, 14), "dim"));
            }
            let (w, p2) = (self.clone(), p.clone());
            let b = button("", Some(&system::title(&p)), "", move || { w.go_on(&p2); w.tab().focus() });
            let p3 = p.clone();
            work::accept(self, &b, true, move || Some(p3.clone()).filter(|p| !system::is_recent(p)));
            let w = self.clone();
            on_click(&b, 3, move |g, _, x, y| w.crumb_menu(&g.widget().unwrap(), x, y, &p));
            if i + 1 == n {
                b.add_css_class("bold");
            }
            ui.crumbs.append(&b);
        }
    }
    /// What can be done with a folder of the path, without going there.
    pub fn crumb_menu(self: &Rc<Self>, at: &gtk::Widget, x: f64, y: f64, p: &Path) {
        if system::is_list(p) {
            return;
        }
        let on = |f: fn(&Rc<Win>, &Path)| {
            let (w, p) = (self.clone(), p.to_path_buf());
            move || f(&w, &p)
        };
        let mut r = vec![item("folder", tr("open"), "", on(|w, p| w.go(p)))];
        // inside an archive there is no folder that other programs could see
        let real = p.is_dir();
        if self.pick.is_none() {
            r.push(item("plus", tr("open_tab"), "", on(|w, p| w.new_tab(p.into(), true))));
            r.push(item("split", tr("open_side"), "", on(|w, p| w.open_side(p))));
            r.push(item_if(real, "term", tr("terminal"), "", on(|w, p| w.terminal(p))));
            r.push(item_if(real, "space", tr("space"), "", on(crate::space::open)));
        }
        r.push(Row::Sep);
        r.push(item("link", tr("copy_path"), "", on(|w, p| w.copy_path(p))));
        r.push(item_if(real, "pin", tr("pin"), "", on(sidebar::pin)));
        menu(at, x, y, r);
    }
    fn edit_path(self: &Rc<Self>) {
        let ui = self.ui();
        clear(&ui.crumbs);
        let e = gtk::Entry::new();
        e.set_has_frame(false);
        e.set_hexpand(true);
        describe(&e, tr("path_hint"));
        if !self.in_list() {
            e.set_text(&self.dir().to_string_lossy());
        }
        ui.crumbs.append(&e);
        e.grab_focus();
        e.select_region(0, -1);
        let w = self.clone();
        e.connect_activate(move |e| {
            // the address of a server
            let t = e.text();
            if t.contains("://") && !t.trim_start().starts_with("file:") || t.starts_with("\\\\") {
                if let Some(uri) = crate::server::address(&t, "smb", "") {
                    let w = w.clone();
                    w.draw_crumbs(&w.dir());
                    glib::idle_add_local_once(move || crate::server::open(&w, &uri, None));
                    return;
                }
            }
            let p = system::typed_path(&t, &w.dir());
            let w = w.clone();
            // canonical form, so that ".." and doubled slashes do not linger
            match p.canonicalize() {
                Ok(p) if p.is_dir() => _ = glib::idle_add_local_once(move || { w.go(&p); w.tab().focus() }),
                Ok(p) if p.is_file() => _ = glib::idle_add_local_once(move || w.go_to_file(&p)),
                _ => w.toast(tr("no_path")),
            }
        });
        let done = {
            let w = Rc::downgrade(self);
            move || {
                let w = w.clone();
                glib::idle_add_local_once(move || {
                    if let Some(w) = w.upgrade() {
                        w.draw_crumbs(&w.dir());
                    }
                });
            }
        };
        let k = gtk::EventControllerKey::new();
        let (d, w) = (done.clone(), self.clone());
        k.connect_key_pressed(move |_, key, _, _| {
            if matches!(key, gdk::Key::Escape | gdk::Key::Down) {
                d();
                w.tab().focus();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        e.add_controller(k);
        let f = gtk::EventControllerFocus::new();
        f.connect_leave(move |_| done());
        e.add_controller(f);
    }

    /// How short the toolbar must be. Two sides bring buttons of their own.
    fn slim(&self) -> u8 {
        let (x, more) = (&self.window, if self.other().is_some() { 130 } else { 0 });
        slimness(if x.is_maximized() { x.width() } else { x.default_width() } - more, self.pick.is_some())
    }
    fn draw_actions(self: &Rc<Self>) {
        let ui = self.ui();
        clear(&ui.act);
        ui.needs.borrow_mut().clear();
        let v = view_of(&self.dir());
        let slim = self.slim();
        self.narrow.set(slim);
        let b = |icon: &str, text: &str, key: &str, side: bool, f: fn(&Rc<Win>)| {
            let w = self.clone();
            let tip = if key.is_empty() { text.to_string() } else { format!("{text} ({key})") };
            button(icon, (slim == 0 || slim == 1 && !side).then_some(text), &tip, move || f(&w))
        };
        let add = |x: gtk::Button, n: Option<Need>| {
            ui.act.append(&x);
            if let Some(n) = n {
                ui.needs.borrow_mut().push((x, n));
            }
        };
        if self.pick.is_some() {
            add(b("nf", tr("new_folder"), "Ctrl+Shift+N", false, work::new_folder), None);
        } else if self.in_archive() {
            add(b("box", tr("extract_all"), "", false, |w| work::extract_here(w, vec![w.archive()])), None);
            add(b("mv", tr("extract_sel"), "", false, |w| work::extract_picked(w, w.paths())), Some(Need::Any));
            add(b("copy", tr("copy"), "Ctrl+C", false, |w| work::copy_out(w, w.paths())), Some(Need::Any));
        } else if self.in_trash() {
            add(b("undo", tr("restore"), "", false, |w| work::restore(w, w.paths())), Some(Need::Any));
            add(b("x", tr("delete_perm"), "Delete", false, |w| work::delete(w, w.paths())), Some(Need::Any));
            add(b("trash", tr("empty_trash"), "", false, |w| work::empty_trash(w, &w.dir())), Some(Need::Full));
        } else if self.in_recent() {
            add(b("l/folder-search", tr("show_in"), "", false, |w| w.show_files(w.paths())), Some(Need::Any));
            add(b("copy", tr("copy"), "Ctrl+C", false, |w| work::put(w, w.paths(), false)), Some(Need::Any));
            ui.act.append(&sep("vsep"));
            add(b("x", tr("re_forget"), "", false, |w| system::forget_recent(&w.paths())), Some(Need::Any));
            add(b("l/eraser", tr("re_clear"), "", false, work::clear_recent), Some(Need::Full));
        } else if self.in_list() {
            add(b("l/folder-search", tr("show_in"), "", false, |w| w.show_files(w.paths())), Some(Need::Any));
            add(b("copy", tr("copy"), "Ctrl+C", false, |w| work::put(w, w.paths(), false)), Some(Need::Any));
            ui.act.append(&sep("vsep"));
            add(b("x", tr("tg_off"), "", false, |w| if let Some(t) = tagging::here(w) { work::tag(w, w.paths(), &t.name, false) }), Some(Need::Any));
            add(b("ren", tr("tg_edit"), "", false, |w| if let Some(t) = tagging::here(w) { tagging::edit(w, w.window.upcast_ref(), Some(t), || {}) }), None);
        } else {
            add(b("nf", tr("new_folder"), "Ctrl+Shift+N", false, work::new_folder), None);
            let f = button("l/file-plus", None, tr("new_file"), || {});
            let w = self.clone();
            f.connect_clicked(move |b| {
                let x = if rtl() { b.width() } else { 0 };
                work::new_file(&w, b.upcast_ref(), x as f64, b.height() as f64 + 4.);
            });
            add(f, None);
            ui.act.append(&sep("vsep"));
            add(b("cut", tr("cut"), "Ctrl+X", false, |w| work::put(w, w.paths(), true)), Some(Need::Any));
            add(b("copy", tr("copy"), "Ctrl+C", false, |w| work::put(w, w.paths(), false)), Some(Need::Any));
            add(b("paste", tr("paste"), "Ctrl+V", false, work::paste), Some(Need::Paste));
            add(b("ren", tr("rename"), "F2", false, |w| w.tab().rename(w)), Some(Need::Any));
            add(b("trash", tr("delete"), "Delete", false, |w| work::trash(w, w.paths())), Some(Need::Any));
            if self.other().is_some() {
                let r = (self.pair().on.get() == 0) != rtl();
                ui.act.append(&sep("vsep"));
                for (icon, k, key, copy) in [(if r { "copy_r" } else { "copy_l" }, "copy_side", "Shift+F5", true), (if r { "move_r" } else { "move_l" }, "move_side", "Shift+F6", false)] {
                    let w = self.clone();
                    add(button(icon, None, &format!("{} ({key})", tr(k)), move || w.send(copy)), Some(Need::Any));
                }
                let w = self.clone();
                add(button("swap", None, &format!("{} (Shift+F3)", tr("cmp_sides")), move || w.compare()), None);
            }
        }
        if self.pick.is_none() {
            ui.act.append(&sep("vsep"));
            add(b("undo", tr("undo"), "Ctrl+Z", true, work::undo), Some(Need::Undo));
        }
        ui.act.append(&spacer());
        let s = b("sort", tr("sort"), "", false, |_| {});
        let w = self.clone();
        s.connect_clicked(move |b| w.sort_menu(b));
        ui.act.append(&s);
        ui.act.append(&sep("vsep"));
        for k in ["icons", "list", "details", "columns"] {
            let w = self.clone();
            let x = button(k, (slim == 0).then_some(tr(k)), tr(k), move || w.set_kind(k));
            if k == "details" {
                x.set_widget_name("tour-view");
            }
            if v.view == k {
                x.add_css_class("on");
            }
            ui.act.append(&x);
        }
        ui.act.append(&sep("vsep"));
        if self.pick.is_none() {
            let w = self.clone();
            let x = button("split", None, &format!("{} (F3)", tr("split")), move || w.split());
            x.set_widget_name("tour-split");
            if self.other().is_some() {
                x.add_css_class("on");
            }
            ui.act.append(&x);
        }
        let i = b("info", tr("info"), "", true, |w| {
            let split = w.other().is_some();
            config::set(|c| if w.pick.is_some() { c.pick_info = !c.pick_info } else if split { c.split_info = !c.split_info } else { c.info = !c.info });
            w.draw_actions();
            w.selection_changed();
        });
        if self.info_on() {
            i.add_css_class("on");
        }
        ui.act.append(&i);
        if self.pick.is_none() {
            let x = b("set", tr("settings"), "Ctrl+,", false, |w| dialogs::settings(w, ""));
            x.set_widget_name("tour-settings");
            ui.act.append(&x);
        }
        self.update_actions();
    }
    pub fn update_actions(&self) {
        if self.tabs.borrow().is_empty() {
            return;
        }
        let (n, len) = (self.tab().sel.selection().size(), self.tab().len());
        let paste = work::can_paste(&WidgetExt::display(&self.window));
        for (b, k) in self.ui().needs.borrow().iter() {
            b.set_sensitive(match k {
                Need::Any => n > 0,
                Need::Paste => paste,
                Need::Undo => {
                    b.set_widget_name("tour-undo");
                    b.set_tooltip_text(Some(&format!("{} (Ctrl+Z)", work::undo_name(false))));
                    work::can_undo()
                }
                Need::Full => len > 0,
            });
        }
    }
    /// A part of the window that the tour points at, and what lies over all.
    pub fn part(&self, name: &str) -> (Option<gtk::Widget>, gtk::Overlay) {
        let ui = self.ui();
        let w = match name {
            "tabs" => Some(ui.tabs.clone().upcast()),
            "side" => Some(ui.sidebar.clone().upcast()),
            "search" => Some(ui.search.clone().upcast()),
            _ => std::iter::successors(ui.act.first_child(), |x| x.next_sibling()).find(|x| x.widget_name() == format!("tour-{name}").as_str()),
        };
        (w.filter(|w: &gtk::Widget| w.is_mapped()), ui.over.clone())
    }
    pub fn in_trash(&self) -> bool {
        Ops::user().is_trash(&self.dir())
    }
    pub fn in_archive(&self) -> bool {
        !self.tabs.borrow().is_empty() && pack::split(&self.dir()).is_some()
    }
    pub fn in_recent(&self) -> bool {
        !self.tabs.borrow().is_empty() && system::is_recent(&self.dir())
    }
    /// Files from all over, not a folder.
    pub fn in_list(&self) -> bool {
        !self.tabs.borrow().is_empty() && system::is_list(&self.dir())
    }
    /// The archive that is open in this tab.
    fn archive(&self) -> PathBuf {
        pack::split(&self.dir()).map(|x| x.0).unwrap_or_default()
    }
    pub fn paths(&self) -> Vec<PathBuf> {
        self.tab().selected().into_iter().map(|e| e.path).collect()
    }
    /// Marks files in every tab that shows their folder.
    pub fn select_in(self: &Rc<Self>, dir: &Path, p: Vec<PathBuf>) {
        for t in self.all().iter().filter(|t| t.dir() == dir && t.query.borrow().is_empty()) {
            t.expect(p.clone(), false);
        }
    }
    /// The same, but the lists stay where they are.
    pub fn select_near(self: &Rc<Self>, dir: &Path, p: Vec<PathBuf>) {
        for t in self.all().iter().filter(|t| t.dir() == dir && t.query.borrow().is_empty()) {
            t.expect_near(p.clone());
        }
    }
    /// These are about to be deleted or moved away by Klasor.
    pub fn leaving(self: &Rc<Self>, p: &[PathBuf]) {
        self.all().iter().for_each(|t| { t.leaving.replace(p.iter().cloned().collect()); });
    }
    pub fn start_rename(self: &Rc<Self>, p: PathBuf) {
        let t = self.tab();
        if !t.query.borrow().is_empty() {
            t.query.borrow_mut().clear();
            self.quiet.set(true);
            self.ui().search.set_text("");
            self.quiet.set(false);
        }
        t.expect(vec![p], true);
        t.load(self, None);
    }
    /// Reads the open folders again. File watching does this too, but not on
    /// every network drive.
    pub fn files_changed(self: &Rc<Self>) {
        for t in self.all().iter() {
            t.load(self, None);
        }
        crate::space::changed();
        crate::compare::changed();
        self.update_actions();
    }
    /// Tabs and sidebar entries go along with a folder that got a new name.
    pub fn follow(self: &Rc<Self>, from: &Path, to: &Path) {
        let new = |p: &Path| p.strip_prefix(from).ok().map(|r| if r.as_os_str().is_empty() { to.to_path_buf() } else { to.join(r) });
        for t in self.all().iter() {
            t.hist.borrow_mut().iter_mut().for_each(|p| if let Some(n) = new(p) { *p = n });
        }
        config::set(|c| {
            c.side.iter_mut().filter_map(|s| s.path.as_mut()).for_each(|p| if let Some(n) = new(p) { *p = n });
            let old: Vec<String> = c.views.keys().filter(|k| new(Path::new(k)).is_some()).cloned().collect();
            for k in old {
                let v = c.views.remove(&k).unwrap();
                c.views.insert(new(Path::new(&k)).unwrap().to_string_lossy().into_owned(), v);
            }
        });
        system::follow_recent(from, to);
        self.refresh();
    }
    pub fn repaint(&self) {
        self.all().iter().for_each(|t| t.repaint());
    }
    /// One step is a tenth. The slider does the rest.
    pub fn zoom_by(self: &Rc<Self>, steps: f64) {
        let z = &self.ui().zoom;
        let now = self.fine.get().filter(|f| (f - z.value()).abs() < 1.).unwrap_or(z.value());
        let new = (now * 1.1f64.powf(steps.clamp(-3., 3.))).clamp(40., 160.);
        // the slider holds whole numbers; small touchpad steps add up here
        self.fine.set(Some(new));
        z.set_value(new.round());
    }
    fn set_kind(self: &Rc<Self>, k: &str) {
        let t = self.tab();
        t.save_widths();
        lend_none();
        set_view(&t.dir(), |v| v.view = k.into());
        t.build(self);
        self.refresh();
        t.focus();
    }
    fn sort_menu(self: &Rc<Self>, at: &gtk::Button) {
        let v = view_of(&self.dir());
        let set = |f: Box<dyn Fn(&mut config::View)>| {
            let w = self.clone();
            move || {
                let t = w.tab();
                set_view(&t.dir(), |v| f(v));
                t.build(&w);
                t.show(&w);
                t.focus();
            }
        };
        let mut r: Vec<Row> = ["name", "modified", "created", "type", "size"].iter().map(|k| item(if v.sort == *k { "ok" } else { "" }, tr(if *k == "modified" && self.in_recent() { "used" } else { k }), "", set(Box::new(|v| (v.sort, v.desc) = (k.to_string(), matches!(*k, "modified" | "created" | "size")))))).collect();
        r.push(Row::Sep);
        for (d, k) in [(false, "asc"), (true, "desc")] {
            r.push(item(if v.desc == d { "ok" } else { "" }, tr(k), "", set(Box::new(move |v| v.desc = d))));
        }
        r.push(Row::Sep);
        r.push(item(if config::get(|c| c.dirs_first) { "ok" } else { "" }, tr("dirs_first"), "", {
            let w = self.clone();
            move || {
                config::set(|c| c.dirs_first = !c.dirs_first);
                w.all().iter().for_each(|t| t.show(&w));
            }
        }));
        r.push(Row::Sep);
        r.push(Row::Head(tr("group").into()));
        for k in ["none", "day", "type"] {
            r.push(item(if v.group == k { "ok" } else { "" }, tr(&format!("g_{k}")), "", set(Box::new(move |v| v.group = k.into()))));
        }
        menu_under(at, r);
    }

    /// The list of a tab was filled or changed.
    pub fn tab_changed(self: &Rc<Self>, t: &Rc<Tab>) {
        if !self.tabs.borrow().is_empty() && Rc::ptr_eq(&self.tab(), t) {
            self.selection_changed();
        }
    }
    fn selection_changed(self: &Rc<Self>) {
        // many changes in one go (dragging a frame) are drawn once
        if self.info_wait.replace(true) {
            return;
        }
        let w = self.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(30), move || {
            w.info_wait.set(false);
            w.draw_info();
        });
    }
    fn draw_info(self: &Rc<Self>) {
        let (ui, t) = (self.ui(), self.tab());
        let s = t.selected();
        let bytes: u64 = s.iter().map(|e| e.size).sum();
        ui.count.set_text(&if s.is_empty() {
            if t.state.get() == State::Loading && t.len() == 0 { String::new() } else { count("item1", "items", t.len() as usize) }
        } else {
            let n = count("sel1", "sels", s.len());
            if s.iter().any(|e| !e.is_dir) { format!("{n}, {}", format::size(bytes)) } else { n }
        });
        self.update_actions();
        pick::update(self);
        self.info_stop.borrow().store(true, Ordering::Relaxed);
        ui.info_scroll.set_visible(self.info_on() && self.window.width() != 0 && self.window.width() >= 820 || self.info_on() && self.window.width() == 0);
        if !ui.info_scroll.is_visible() {
            return;
        }
        clear(&ui.info);
        if s.len() > 1 {
            let pv = css(vbox(0), "pv");
            pv.set_margin_bottom(12);
            let ic = icons::FileIcon::new(104);
            if s[0].vault { ic.set_vault() } else if s[0].is_dir { ic.set_dir() } else { ic.set_file(&s[0].ext(), None) }
            ic.set_vexpand(true);
            pv.set_vexpand(false);
            pv.append(&ic);
            ui.info.append(&pv);
            ui.info.append(&css(name_label(&count("item1", "items", s.len())), "title"));
            ui.info.append(&css(name_label(tr("together")), "dim"));
            let d = s.iter().filter(|e| e.is_dir).count();
            let g = facts(&[(tr("folders").into(), d.to_string()), (tr("files").into(), (s.len() - d).to_string()), (tr("size").into(), format::size(bytes))]);
            g.set_margin_top(12);
            ui.info.append(&g);
            return;
        }
        if s.is_empty() && system::is_recent(&t.dir()) {
            let pv = css(vbox(0), "pv");
            pv.set_margin_bottom(12);
            let g = Glyph::sized("recent", 72);
            g.set_halign(gtk::Align::Center);
            g.set_valign(gtk::Align::Center);
            g.set_vexpand(true);
            pv.append(&g);
            pv.set_vexpand(false);
            ui.info.append(&pv);
            ui.info.append(&css(name_label(tr("recent")), "title"));
            ui.info.append(&css(wrap_label(tr("re_about")), "dim"));
            return;
        }
        if let Some(tag) = tagging::here(self).filter(|_| s.is_empty()) {
            let pv = css(vbox(0), "pv");
            pv.set_margin_bottom(12);
            let g = tagging::mark(&tag, 72);
            g.set_halign(gtk::Align::Center);
            g.set_valign(gtk::Align::Center);
            g.set_vexpand(true);
            pv.append(&g);
            pv.set_vexpand(false);
            ui.info.append(&pv);
            ui.info.append(&css(name_label(&tag.label()), "title"));
            ui.info.append(&css(wrap_label(tr("tg_about")), "dim"));
            return;
        }
        let one = s.into_iter().next().unwrap_or_else(|| Entry::new(t.dir()));
        self.info_stop.replace(dialogs::describe_entry(&ui.info, &one, true, self.window.scale_factor()));
        let w = self.clone();
        let b = css(button("", Some(tr("all_props")), "", move || dialogs::properties(&w, &one)), "lk");
        b.set_halign(gtk::Align::Start);
        b.set_margin_top(8);
        ui.info.append(&b);
    }
    pub fn toast_undo(self: &Rc<Self>, t: &str) {
        self.toast_for(t, 7000);
        self.ui().toast_undo.set_visible(true);
        self.ui().toast.set_can_target(true);
    }
    /// Adds a line to what is being said, or says it.
    pub fn toast_more(self: &Rc<Self>, t: &str) {
        let ui = self.ui();
        let undo = ui.toast_undo.is_visible();
        let now = if ui.toast.reveals_child() { format!("{}\n{t}", ui.toast_text.text()) } else { t.into() };
        if undo { self.toast_undo(&now) } else { self.toast(&now) }
    }
    pub fn toast(self: &Rc<Self>, t: &str) {
        self.toast_for(t, 5000);
    }
    fn toast_for(self: &Rc<Self>, t: &str, ms: u64) {
        let ui = self.ui();
        ui.toast_undo.set_visible(false);
        ui.toast.set_can_target(false);
        ui.toast_text.set_text(t);
        ui.toast.set_reveal_child(true);
        let n = self.toasts.get() + 1;
        self.toasts.set(n);
        let w = Rc::downgrade(self);
        glib::timeout_add_local_once(std::time::Duration::from_millis(ms), move || {
            if let Some(w) = w.upgrade().filter(|w| w.toasts.get() == n) {
                w.ui().toast.set_reveal_child(false);
            }
        });
    }

    fn keep_tabs(&self) {
        if self.pick.is_some() {
            return;
        }
        // names that are not valid text cannot be written to the settings
        // and those in a vault should not be
        let text = |p: &PathBuf| p.to_str().is_some() && !vault::inside(p);
        let all: Vec<(PathBuf, Option<PathBuf>)> = self.tabs.borrow().iter().map(|p| { let s = p.sides.borrow(); (s[0].dir(), s.get(1).map(|t| t.dir()).filter(text)) }).collect();
        let on = all.iter().take(self.on.get()).filter(|p| text(&p.0)).count();
        let (tabs, beside): (Vec<_>, Vec<_>) = all.into_iter().filter(|p| text(&p.0)).unzip();
        if config::get(|c| c.keep_tabs && (c.tabs != tabs || c.tab != on || c.beside != beside)) {
            config::set(|c| (c.tabs, c.tab, c.beside) = (tabs, on, beside));
        }
    }
    /// Also while Klasor is open, so that a crash or a power cut loses nothing.
    fn keep_tabs_soon(self: &Rc<Self>) {
        if self.tabs_wait.replace(true) {
            return;
        }
        let w = Rc::downgrade(self);
        glib::timeout_add_local_once(std::time::Duration::from_secs(1), move || {
            if let Some(w) = w.upgrade().filter(|w| w.window.application().is_some()) {
                w.tabs_wait.set(false);
                w.keep_tabs();
            }
        });
    }

    // going places
    /// Goes to the tab that already shows this folder, or opens one.
    pub fn show_folder(self: &Rc<Self>, p: PathBuf) {
        match self.find(&p) {
            Some((i, k)) => self.front(i, k),
            None => self.new_tab(p, true),
        }
    }
    /// The tab, and the side in it, that shows this folder; the front one first.
    fn find(&self, p: &Path) -> Option<(usize, usize)> {
        let tabs = self.tabs.borrow();
        let on = self.on.get().min(tabs.len());
        (on..tabs.len()).chain(0..on).find_map(|i| Some((i, tabs[i].sides.borrow().iter().position(|t| t.dir() == p)?)))
    }
    fn front(self: &Rc<Self>, i: usize, side: usize) {
        self.tabs.borrow()[i].on.set(side);
        if i == self.on.get() {
            let w = self.clone();
            glib::idle_add_local_once(move || w.show_tab());
        } else {
            self.select_tab(i);
        }
    }

    // two sides
    /// Keys and buttons work on this list from now on.
    pub fn activate(self: &Rc<Self>, t: &Rc<Tab>) {
        let p = self.pair();
        let Some(i) = p.sides.borrow().iter().position(|x| Rc::ptr_eq(x, t)) else { return };
        if p.on.replace(i) == i {
            return;
        }
        self.quiet.set(true);
        self.ui().search.set_text(&t.query.borrow());
        self.quiet.set(false);
        self.refresh();
    }
    fn add_side(self: &Rc<Self>, p: &Rc<Pair>, dir: PathBuf) {
        let t = self.make_tab(dir);
        p.now().save_widths();
        p.sides.borrow_mut().push(t.clone());
        p.on.set(1);
        p.place();
        p.sides.borrow()[0].build(self);
        t.build(self);
        t.load(self, None);
        // half and half, while the panels around find their places
        let end = glib::monotonic_time() + 400_000;
        p.root.add_tick_callback(move |r, _| {
            if r.width() > 0 && r.position() != r.width() / 2 {
                r.set_position(r.width() / 2);
            }
            if r.width() > 0 && glib::monotonic_time() > end { glib::ControlFlow::Break } else { glib::ControlFlow::Continue }
        });
    }
    /// Compares the folders of the two sides, the first one first.
    fn compare(self: &Rc<Self>) {
        let dirs: Vec<PathBuf> = self.pair().sides.borrow().iter().map(|t| t.dir()).collect();
        match &dirs[..] {
            [a, b] => crate::compare::open(self, a, b),
            _ => self.toast(tr("cmp_need")),
        }
    }
    /// Splits the tab, or leaves only the side in use.
    fn split(self: &Rc<Self>) {
        let p = self.pair();
        match p.other() {
            Some(t) => self.close_side(&t),
            None => {
                let dir = p.was.take().unwrap_or_else(|| self.dir());
                self.open_side(&dir);
            }
        }
    }
    /// Shows a folder on the other side, which is opened if need be.
    fn open_side(self: &Rc<Self>, dir: &Path) {
        if vault::is(dir) {
            return vault::enter(self, dir, |w, at| w.open_side(at));
        }
        let p = self.pair();
        match p.other() {
            Some(t) => self.go_in(&t, dir),
            None => {
                self.add_side(&p, dir.into());
                let w = self.clone();
                glib::idle_add_local_once(move || w.show_tab());
            }
        }
    }
    fn close_side(self: &Rc<Self>, t: &Rc<Tab>) {
        let Some(p) = self.tabs.borrow().iter().find(|p| p.sides.borrow().len() > 1 && p.sides.borrow().iter().any(|x| Rc::ptr_eq(x, t))).cloned() else { return };
        t.save_widths();
        t.close();
        p.was.replace(Some(t.dir()));
        p.sides.borrow_mut().retain(|x| !Rc::ptr_eq(x, t));
        p.on.set(0);
        p.place();
        p.now().build(self);
        let w = self.clone();
        glib::idle_add_local_once(move || w.show_tab());
    }
    /// Copies or moves the marked files to the folder on the other side.
    fn send(self: &Rc<Self>, copy: bool) {
        let (Some(t), v) = (self.other(), self.paths()) else { return };
        if v.is_empty() || self.in_trash() {
            return;
        }
        if t.dir() == self.dir() {
            return self.toast(tr("same_side"));
        }
        if self.in_archive() {
            return self.toast(tr("ar_sealed"));
        }
        work::transfer(self, v, t.dir(), copy);
    }

    /// Opens the folder of these files with the files marked.
    pub fn show_files(self: &Rc<Self>, p: Vec<PathBuf>) {
        let mut dirs: Vec<PathBuf> = p.iter().filter_map(|p| p.parent()).map(Into::into).collect();
        dirs.dedup();
        for d in dirs {
            let t = match self.find(&d) {
                Some((i, k)) => {
                    self.front(i, k);
                    self.tabs.borrow()[i].now()
                }
                None => {
                    self.new_tab(d.clone(), true);
                    self.tab()
                }
            };
            t.expect(p.iter().filter(|p| p.parent() == Some(&d)).cloned().collect(), false);
            t.load(self, None);
        }
    }
    fn make_tab(self: &Rc<Self>, p: PathBuf) -> Rc<Tab> {
        let t = Tab::new(p);
        let w = Rc::downgrade(self);
        t.sel.connect_selection_changed(move |_, _, _| {
            if let Some(w) = w.upgrade() {
                w.selection_changed();
            }
        });
        // touching a side with any button brings the keys and buttons to it
        let g = gtk::GestureClick::new();
        g.set_button(0);
        g.set_propagation_phase(gtk::PropagationPhase::Capture);
        let (w, me) = (Rc::downgrade(self), Rc::downgrade(&t));
        g.connect_pressed(move |_, _, _, _| {
            if let (Some(w), Some(t)) = (w.upgrade(), me.upgrade()) {
                w.activate(&t);
            }
        });
        t.pane.add_controller(g);
        let (w, me) = (Rc::downgrade(self), Rc::downgrade(&t));
        on_click(&t.head, 1, move |_, _, _, _| {
            if let (Some(w), Some(t)) = (w.upgrade(), me.upgrade()) {
                w.activate(&t);
                t.focus();
            }
        });
        let (w, me) = (Rc::downgrade(self), Rc::downgrade(&t));
        for (b, inside) in [(&t.seek_names, false), (&t.seek_inside, true)] {
            let (w, me) = (Rc::downgrade(self), Rc::downgrade(&t));
            b.connect_clicked(move |_| {
                if let (Some(w), Some(t)) = (w.upgrade(), me.upgrade()) {
                    config::set(|c| c.search_inside = inside);
                    t.load(&w, None);
                }
            });
        }
        let x = css(button("", None, tr("close_side"), move || {
            if let (Some(w), Some(t)) = (w.upgrade(), me.upgrade()) {
                // after the click is over: this takes the button away
                glib::idle_add_local_once(move || w.close_side(&t));
            }
        }), "x");
        x.set_child(Some(&Glyph::sized("x", 14)));
        x.set_valign(gtk::Align::Center);
        t.head.append(&x);
        t
    }
    pub fn new_tab(self: &Rc<Self>, p: PathBuf, front: bool) {
        // a window for choosing has one tab only
        if self.pick.is_some() && !self.tabs.borrow().is_empty() {
            return self.go(&p);
        }
        if vault::is(&p) {
            return vault::enter(self, &p, move |w, at| w.new_tab(at.into(), front));
        }
        let t = self.make_tab(p);
        let root = gtk::Paned::new(gtk::Orientation::Horizontal);
        root.set_shrink_start_child(false);
        root.set_shrink_end_child(false);
        root.set_wide_handle(true);
        let p = Rc::new(Pair { sides: RefCell::new(vec![t.clone()]), on: Cell::new(0), root, was: RefCell::default() });
        p.place();
        self.ui().stack.add_child(&p.root);
        self.tabs.borrow_mut().push(p);
        t.build(self);
        t.load(self, None);
        if front || self.tabs.borrow().len() == 1 {
            self.on.set(self.tabs.borrow().len() - 1);
            self.show_tab();
        } else {
            self.draw_tabs();
        }
    }
    /// A new tab, with its path marked: ready to copy or to type over.
    fn blank_tab(self: &Rc<Self>) {
        self.new_tab(glib::home_dir(), true);
        // after the click is over, or the button would take the focus back
        let w = self.clone();
        glib::idle_add_local_once(move || w.edit_path());
    }
    fn select_tab(self: &Rc<Self>, i: usize) {
        if i < self.tabs.borrow().len() && i != self.on.get() {
            self.tab().save_widths();
            self.on.set(i);
            // after the click is over: this redraws the button that was clicked
            let w = self.clone();
            glib::idle_add_local_once(move || w.show_tab());
        }
    }
    fn close_tab(self: &Rc<Self>, i: usize) {
        if self.tabs.borrow().len() == 1 {
            return self.window.close();
        }
        let t = self.tabs.borrow_mut().remove(i);
        t.sides.borrow().iter().for_each(|t| t.close());
        self.closed.borrow_mut().push(t.now().dir());
        self.ui().stack.remove(&t.root);
        let on = self.on.get();
        if on > i || on >= self.tabs.borrow().len() {
            self.on.set(on - 1);
        }
        let w = self.clone();
        glib::idle_add_local_once(move || w.show_tab());
    }
    fn close_others(self: &Rc<Self>, i: usize) {
        for k in (0..self.tabs.borrow().len()).rev().filter(|k| *k != i) {
            self.close_tab(k);
        }
    }
    fn reopen(self: &Rc<Self>) {
        let p = self.closed.borrow_mut().pop();
        if let Some(p) = p {
            self.new_tab(p, true);
        }
    }
    pub fn go(self: &Rc<Self>, p: &Path) {
        lend(p, false);
        self.go_in(&self.tab(), p);
    }
    /// The same, from what is shown now: columns go on.
    pub fn go_on(self: &Rc<Self>, p: &Path) {
        self.lend(p);
        self.go_in(&self.tab(), p);
    }
    fn lend(&self, p: &Path) {
        lend(p, config::get(|c| c.per_folder) && self.tab().in_columns());
    }
    /// Takes every list that shows this folder, or one in it, home.
    pub fn leave(self: &Rc<Self>, p: &Path) {
        self.leave_to(p, &glib::home_dir());
    }
    /// The same, to another folder. No way leads back into what is gone.
    pub fn leave_to(self: &Rc<Self>, p: &Path, to: &Path) {
        self.closed.borrow_mut().retain(|d| !d.starts_with(p));
        for t in self.all() {
            let was = t.dir();
            if was.starts_with(p) {
                self.go_in(&t, to);
            }
            let now = t.dir();
            // a server that has to be asked first may keep the list where it is
            if now.starts_with(p) || !t.hist.borrow().iter().any(|d| d.starts_with(p)) {
                continue;
            }
            let before = t.hist.borrow()[..t.at.get()].iter().filter(|d| d.starts_with(p)).count();
            t.hist.borrow_mut().retain(|d| !d.starts_with(p));
            t.at.set(t.at.get() - before);
        }
        self.refresh();
    }
    pub fn go_in(self: &Rc<Self>, t: &Rc<Tab>, p: &Path) {
        if crate::server::wake(self, p) {
            return;
        }
        if vault::is(p) {
            let t = t.clone();
            return vault::enter(self, p, move |w, at| {
                lend(at, config::get(|c| c.per_folder) && t.in_columns());
                w.go_in(&t, at)
            });
        }
        if t.dir() != p || !t.query.borrow().is_empty() {
            t.save_widths();
            if t.dir() != p {
                let i = t.at.get() + 1;
                let mut h = t.hist.borrow_mut();
                h.truncate(i);
                h.push(p.into());
                t.at.set(i);
            }
            self.arrive(t, None);
        }
    }
    fn arrive(self: &Rc<Self>, t: &Rc<Tab>, select: Option<PathBuf>) {
        t.query.borrow_mut().clear();
        t.sel.unselect_all();
        t.first.set(false);
        t.build_for(self, select.as_deref());
        t.load(self, select);
        let w = self.clone();
        glib::idle_add_local_once(move || w.show_tab());
    }
    pub fn go_to_file(self: &Rc<Self>, p: &Path) {
        let t = self.tab();
        self.lend(p.parent().unwrap());
        let i = t.at.get() + 1;
        t.hist.borrow_mut().truncate(i);
        t.hist.borrow_mut().push(p.parent().unwrap().into());
        t.at.set(i);
        self.arrive(&t, Some(p.into()));
    }
    fn step(self: &Rc<Self>, d: isize) {
        let t = self.tab();
        let Some(i) = t.at.get().checked_add_signed(d).filter(|i| *i < t.hist.borrow().len()) else { return };
        let was = t.dir();
        t.save_widths();
        t.at.set(i);
        // coming back from a folder leaves it marked
        let sel = (was.parent() == Some(&t.dir())).then_some(was);
        self.arrive(&t, sel);
    }
    fn up(self: &Rc<Self>) {
        let d = self.dir();
        // out of a vault, to the folder it lies in
        let d = vault::behind(&d).unwrap_or(d);
        if d.parent().is_some() && !system::is_list(&d) {
            self.go_to_file(&d);
        }
    }
    /// Into the marked folder, to its first file.
    fn enter(self: &Rc<Self>) {
        let t = self.tab();
        match &t.selected()[..] {
            [e] if e.is_dir => {
                self.go_on(&e.path);
                t.first.set(t.dir() == e.path);
            }
            [] if t.len() > 0 => t.go_to(0),
            _ => {}
        }
    }
    fn search(self: &Rc<Self>, q: &str) {
        if self.quiet.get() {
            return;
        }
        let t = self.tab();
        t.query.replace(q.into());
        let (w, q, t) = (self.clone(), q.to_string(), t);
        // waits for a pause in the typing, longer when files are to be read
        let pause = if t.inside() { 420 } else { 180 };
        glib::timeout_add_local_once(std::time::Duration::from_millis(pause), move || {
            if *t.query.borrow() == q {
                t.load(&w, None);
            }
        });
    }
    pub fn open_entry(self: &Rc<Self>, e: &Entry) {
        self.tab().slow.set(self.tab().slow.get() + 1);
        if e.is_dir {
            return self.go_on(&e.path);
        }
        if self.pick.is_some() {
            return pick::activate(self, e);
        }
        if self.in_archive() {
            return work::open_packed(self, e);
        }
        if pack::is_archive(&e.name) {
            match config::get(|c| c.archives.clone()).as_str() {
                "look" => return self.go_on(&e.path),
                "app" => {}
                how => return work::extract_open(self, e.path.clone(), how != "unpack"),
            }
        }
        if e.ext() == "appimage" && !system::is_far(&e.path) {
            return if crate::own::runs(e).is_some() { crate::own::start(self, &e.path) } else { crate::own::allow(self, &e.path) };
        }
        self.launch(e);
    }
    pub fn launch(self: &Rc<Self>, e: &Entry) {
        match system::default_app(e) {
            Some(a) => {
                if !system::launch(&a, std::slice::from_ref(&e.path), &WidgetExt::display(&self.window)) {
                    self.toast(&trn("open_failed", format::isolate(&e.name)));
                }
            }
            None => {
                self.toast(&trn("no_app", format::isolate(&e.name)));
                dialogs::open_with(self, e);
            }
        }
    }
    fn open_selected(self: &Rc<Self>) {
        if self.pick.is_some() {
            return pick::accept(self);
        }
        let s = self.tab().selected();
        if let [e] = &s[..] {
            return self.open_entry(e);
        }
        for e in s.iter().take(20) {
            if e.is_dir { self.new_tab(e.path.clone(), false) } else { self.open_entry(e) }
        }
    }
    fn copy_path(self: &Rc<Self>, p: &Path) {
        self.window.clipboard().set_text(&p.to_string_lossy());
        self.toast(tr("path_copied"));
    }
    pub fn terminal(self: &Rc<Self>, p: &Path) {
        if !system::terminal(p, &config::get(|c| c.terminal.clone())) {
            self.toast(tr("no_terminal"));
        }
    }

    pub fn file_menu(self: &Rc<Self>, at: &gtk::Widget, x: f64, y: f64) {
        let s = self.tab().selected();
        let Some(e) = s.first().cloned() else { return };
        let one = s.len() == 1;
        let has = |k: &str| config::get(|c| c.menu_has(k));
        let on = |f: fn(&Rc<Win>, &Entry)| {
            let (w, e) = (self.clone(), e.clone());
            move || f(&w, &e)
        };
        if self.in_archive() && self.pick.is_none() {
            return menu(at, x, y, vec![
                item_if(one, if e.is_dir { "folder" } else { "open" }, tr("open"), "Enter", on(|w, e| w.open_entry(e))),
                item("eye", tr("look"), "Space", on(|w, _| { crate::look::open(w); })),
                Row::Sep,
                item("mv", tr("extract_sel"), "", on(|w, _| work::extract_picked(w, w.paths()))),
                item("copy", tr("copy"), "Ctrl+C", on(|w, _| work::copy_out(w, w.paths()))),
                Row::Sep,
                item_if(one, "info", tr("properties"), "Alt+Enter", on(dialogs::properties)),
            ]);
        }
        if self.pick.is_some() {
            return menu(at, x, y, vec![
                item("ok", tr("open"), "Enter", on(|w, _| pick::accept(w))),
                item("eye", tr("look"), "Space", on(|w, _| { crate::look::open(w); })),
                item_if(one, "ren", tr("rename"), "F2", on(|w, _| w.tab().rename(w))),
                item_if(one && e.is_dir, "pin", tr("pin"), "", on(|w, e| sidebar::pin(w, &e.path))),
                Row::Sep,
                item_if(one, "info", tr("properties"), "Alt+Enter", on(dialogs::properties)),
            ]);
        }
        let title = match system::default_app(&e).filter(|_| one && !e.is_dir) {
            Some(a) => trn("open_with_app", format::isolate(&a.display_name())),
            None => tr("open").into(),
        };
        if self.in_trash() {
            return menu(at, x, y, vec![
                item("undo", tr("restore"), "", on(|w, _| work::restore(w, w.paths()))),
                Row::Sep,
                item("x", tr("delete_perm"), "Delete", on(|w, _| work::delete(w, w.paths()))),
                item_if(one, "info", tr("properties"), "Alt+Enter", on(dialogs::properties)),
            ]);
        }
        let mut r = vec![item(if e.is_dir { "folder" } else { "open" }, title, "Enter", on(|w, _| w.open_selected()))];
        if has("look") {
            r.push(item("eye", tr("look"), "Space", on(|w, _| { crate::look::open(w); })));
        }
        if one && has("run") && crate::own::runs(&e).is_some() {
            r.push(item("l/play", tr("run"), "", on(|w, e| crate::own::start(w, &e.path))));
        }
        if e.found_in.is_some() {
            r.push(item("l/folder-search", tr("show_in"), "", on(|w, _| w.show_files(w.paths()))));
        }
        if e.is_dir {
            if has("open_tab") {
                r.push(item("plus", tr("open_tab"), "", on(|w, _| w.tab().selected().into_iter().filter(|e| e.is_dir).for_each(|e| w.new_tab(e.path, false)))));
            }
            if has("open_side") {
                r.push(item_if(one, "split", tr("open_side"), "", on(|w, e| w.open_side(&e.path))));
            }
            if s.len() == 2 && s[1].is_dir {
                let (w, a, b) = (self.clone(), s[0].path.clone(), s[1].path.clone());
                r.push(item("swap", tr("cmp_two"), "", move || crate::compare::open(&w, &a, &b)));
            }
            if has("space") {
                r.push(item_if(one, "space", tr("space"), "", on(|w, e| crate::space::open(w, &e.path))));
            }
            if has("terminal") {
                r.push(item_if(one, "term", tr("terminal"), "", on(|w, e| w.terminal(&e.path))));
            }
        } else if has("open_with") {
            r.push(item_if(one, "open", tr("open_with"), "", on(dialogs::open_with)));
        }
        r.push(Row::Sep);
        r.push(item("cut", tr("cut"), "Ctrl+X", on(|w, _| work::put(w, w.paths(), true))));
        r.push(item("copy", tr("copy"), "Ctrl+C", on(|w, _| work::put(w, w.paths(), false))));
        if !self.in_list() && work::can_paste(&WidgetExt::display(&self.window)) {
            r.push(item("paste", work::paste_name(&WidgetExt::display(&self.window)), "Ctrl+V", on(|w, _| work::paste(w))));
        }
        if has("move_to") {
            r.push(item("mv", tr("move_to"), "", on(|w, _| work::choose(w, w.paths(), false))));
        }
        if has("copy_to") {
            r.push(item("copy", tr("copy_to"), "", on(|w, _| work::choose(w, w.paths(), true))));
        }
        if self.other().is_some() {
            r.push(item("mv", tr("move_side"), "Shift+F6", on(|w, _| w.send(false))));
            r.push(item("copy", tr("copy_side"), "Shift+F5", on(|w, _| w.send(true))));
        }
        let packed = has("extract") && s.iter().all(|e| !e.is_dir && pack::is_archive(&e.name));
        if packed || has("compress") || has("lock_up") {
            r.push(Row::Sep);
        }
        if packed {
            r.push(item_if(one, "search", tr("ar_look"), "", on(|w, e| w.go(&e.path))));
            r.push(item("box", tr("extract_here"), "", on(|w, _| work::extract_here(w, w.paths()))));
            r.push(item("mv", tr("extract"), "", on(|w, _| work::extract_to(w, w.paths()))));
        }
        if has("compress") {
            r.push(item("box", tr("compress"), "", on(|w, _| dialogs::compress(w, w.paths()))));
        }
        if has("lock_up") {
            r.push(item("l/lock-keyhole", tr("lock_up"), "", on(|w, _| vault::zip(w, w.paths()))));
        }
        if one && e.vault {
            r.push(Row::Sep);
            if let Some(at) = vault::at(&e.path) {
                let w = self.clone();
                r.push(item("l/lock", tr("vl_lock"), "", move || vault::lock(&w, &at, |_| {})));
            }
            r.push(item("l/key-round", tr("vl_change"), "", on(|w, e| vault::change(w, &e.path))));
            r.push(item("l/lightbulb", tr("vl_hint_menu"), "", on(|w, e| vault::change_hint(w, &e.path))));
        }
        r.extend(crate::own::rows(self, at, x, y, &s, false));
        r.push(Row::Sep);
        if has("tag") {
            let (w, a) = (self.clone(), at.clone());
            r.push(item("l/tag", tr("tag"), "Ctrl+G", move || tagging::choose(&w, &a, x, y)));
        }
        r.push(item("ren", tr(if one { "rename" } else { "rename_many" }), "F2", on(|w, _| w.tab().rename(w))));
        if has("copy_path") {
            r.push(item_if(one, "link", tr("copy_path"), "", on(|w, e| w.copy_path(&e.path))));
        }
        if e.is_dir && has("pin") {
            r.push(item_if(one, "pin", tr("pin"), "", on(|w, e| sidebar::pin(w, &e.path))));
        }
        r.push(Row::Sep);
        if let Some(t) = tagging::here(self) {
            let w = self.clone();
            r.push(item("x", tr("tg_off"), "", move || work::tag(&w, w.paths(), &t.name, false)));
        }
        if self.in_recent() {
            r.push(item("x", tr("re_forget"), "", on(|w, _| system::forget_recent(&w.paths()))));
        }
        r.push(item("trash", tr("to_trash"), "Delete", on(|w, _| work::trash(w, w.paths()))));
        if has("delete_perm") {
            r.push(item("x", tr("delete_perm"), "Shift+Delete", on(|w, _| work::delete(w, w.paths()))));
        }
        if has("properties") {
            r.push(Row::Sep);
            r.push(item_if(one, "info", tr("properties"), "Alt+Enter", on(dialogs::properties)));
        }
        menu(at, x, y, r);
    }
    pub fn folder_menu(self: &Rc<Self>, at: &gtk::Widget, x: f64, y: f64) {
        let has = |k: &str| config::get(|c| c.menu_has(k));
        let on = |f: fn(&Rc<Win>)| {
            let w = self.clone();
            move || f(&w)
        };
        if self.pick.is_some() {
            let there = !self.in_list();
            return menu(at, x, y, vec![
                item_if(there, "nf", tr("new_folder"), "Ctrl+Shift+N", on(work::new_folder)),
                item_if(there, "pin", tr("pin"), "", on(|w| sidebar::pin(w, &w.dir()))),
                Row::Sep,
                item("refresh", tr("refresh"), "F5", on(|w| w.tab().load(w, None))),
                item(if config::get(|c| c.hidden) { "ok" } else { "" }, tr("hidden"), "Ctrl+H", on(|w| w.toggle_hidden())),
            ]);
        }
        if self.in_archive() {
            return menu(at, x, y, vec![
                item("box", tr("extract_all"), "", on(|w| work::extract_here(w, vec![w.archive()]))),
                item("mv", tr("extract"), "", on(|w| work::extract_to(w, vec![w.archive()]))),
                Row::Sep,
                item("ok", tr("select_all"), "Ctrl+A", on(|w| { w.tab().sel.select_all(); })),
            ]);
        }
        let mut r = vec![];
        if self.in_trash() {
            r.push(item_if(self.tab().len() > 0, "trash", tr("empty_trash"), "", on(|w| work::empty_trash(w, &w.dir()))));
        } else if let Some(t) = tagging::here(self) {
            let w = self.clone();
            return menu(at, x, y, vec![
                item("ren", tr("tg_edit"), "", move || tagging::edit(&w, w.window.upcast_ref(), Some(t.clone()), || {})),
                Row::Sep,
                item("ok", tr("select_all"), "Ctrl+A", on(|w| { w.tab().sel.select_all(); })),
                item_if(work::can_undo(), "undo", work::undo_name(false), "Ctrl+Z", on(work::undo)),
                item_if(work::can_redo(), "redo", work::undo_name(true), "Ctrl+Y", on(work::redo)),
                item("refresh", tr("refresh"), "F5", on(|w| w.tab().load(w, None))),
            ]);
        } else if self.in_list() {
            return menu(at, x, y, vec![
                item_if(self.tab().len() > 0, "l/eraser", tr("re_clear"), "", on(work::clear_recent)),
                Row::Sep,
                item("ok", tr("select_all"), "Ctrl+A", on(|w| { w.tab().sel.select_all(); })),
                item_if(work::can_undo(), "undo", work::undo_name(false), "Ctrl+Z", on(work::undo)),
                item_if(work::can_redo(), "redo", work::undo_name(true), "Ctrl+Y", on(work::redo)),
                item("refresh", tr("refresh"), "F5", on(|w| w.tab().load(w, None))),
                item(if config::get(|c| c.hidden) { "ok" } else { "" }, tr("hidden"), "Ctrl+H", on(|w| w.toggle_hidden())),
            ]);
        } else {
            r.push(item("nf", tr("new_folder"), "Ctrl+Shift+N", on(work::new_folder)));
            let (w, a) = (self.clone(), at.clone());
            r.push(item("l/file-plus", tr("new_file_menu"), "", move || work::new_file(&w, &a, x, y)));
            if has("vl_new") && !vault::inside(&self.dir()) && !system::is_far(&self.dir()) {
                r.push(item("l/lock", tr("vl_new"), "", on(vault::create)));
            }
            if let Some((at, w)) = Some(self.dir()).filter(|d| vault::is_top(d)).map(|d| (d, self.clone())) {
                r.push(item("l/lock", tr("vl_lock"), "", move || vault::lock(&w, &at, |_| {})));
            }
            r.push(item_if(work::can_paste(&WidgetExt::display(&self.window)), "paste", work::paste_name(&WidgetExt::display(&self.window)), "Ctrl+V", on(work::paste)));
        }
        r.push(Row::Sep);
        if self.other().is_some() && !self.in_trash() {
            r.push(item("swap", tr("cmp_sides"), "Shift+F3", on(|w| w.compare())));
        }
        if has("space") {
            r.push(item("space", tr("space"), "", on(|w| crate::space::open(w, &w.dir()))));
        }
        if has("terminal") {
            r.push(item("term", tr("terminal"), "", on(|w| w.terminal(&w.dir()))));
        }
        if has("copy_path") {
            r.push(item("link", tr("copy_path"), "", on(|w| w.copy_path(&w.dir()))));
        }
        if has("pin") {
            r.push(item("pin", tr("pin"), "", on(|w| sidebar::pin(w, &w.dir()))));
        }
        if !self.in_trash() {
            r.extend(crate::own::rows(self, at, x, y, &[Entry::new(self.dir())], true));
        }
        r.push(Row::Sep);
        r.push(item("ok", tr("select_all"), "Ctrl+A", on(|w| { w.tab().sel.select_all(); })));
        r.push(item_if(work::can_undo(), "undo", work::undo_name(false), "Ctrl+Z", on(work::undo)));
        r.push(item_if(work::can_redo(), "redo", work::undo_name(true), "Ctrl+Y", on(work::redo)));
        r.push(item("refresh", tr("refresh"), "F5", on(|w| w.tab().load(w, None))));
        r.push(item(if config::get(|c| c.hidden) { "ok" } else { "" }, tr("hidden"), "Ctrl+H", on(|w| w.toggle_hidden())));
        if has("properties") {
            r.push(Row::Sep);
            r.push(item("info", tr("properties"), "Alt+Enter", on(|w| dialogs::properties(w, &Entry::new(w.dir())))));
        }
        menu(at, x, y, r);
    }
    fn toggle_hidden(self: &Rc<Self>) {
        config::set(|c| c.hidden = !c.hidden);
        self.all().iter().for_each(|t| t.show(self));
    }

    /// Column choices in the header's own menu.
    fn actions(self: &Rc<Self>) {
        for k in col_actions() {
            let a = gio::SimpleAction::new_stateful(&format!("col-{k}"), None, &col_on(k).to_variant());
            let w = self.clone();
            a.connect_activate(move |_, _| {
                let on = !col_on(k);
                w.all().iter().for_each(|t| t.save_widths());
                config::set(|c| if k == "times" { c.times = on } else { c.columns.insert(k.into(), on); });
                let w = w.clone();
                glib::idle_add_local_once(move || {
                    w.columns_changed();
                    w.tab().focus();
                });
            });
            self.window.add_action(&a);
        }
    }
    /// Other columns in the table: it is made anew in every tab.
    pub fn columns_changed(self: &Rc<Self>) {
        self.all().iter().for_each(|t| t.build(self));
        self.sync_actions();
    }
    fn sync_actions(&self) {
        for k in col_actions() {
            if let Some(a) = self.window.lookup_action(&format!("col-{k}")).and_downcast::<gio::SimpleAction>() {
                a.set_state(&col_on(k).to_variant());
            }
        }
    }
    fn keys(self: &Rc<Self>) {
        let w = Rc::downgrade(self);
        self.window.connect_default_width_notify(move |_| {
            if let Some(w) = w.upgrade().filter(|w| w.ui.borrow().is_some() && !w.tabs.borrow().is_empty()) {
                if w.slim() != w.narrow.get() {
                    w.draw_actions();
                }
                w.selection_changed();
                let w = Rc::downgrade(&w);
                glib::idle_add_local_once(move || if let Some(w) = w.upgrade() { w.fit_side() });
            }
        });
        let k = gtk::EventControllerKey::new();
        k.set_propagation_phase(gtk::PropagationPhase::Capture);
        let w = Rc::downgrade(self);
        k.connect_key_pressed(move |_, key, code, m| {
            let Some(w) = w.upgrade() else { return glib::Propagation::Proceed };
            if w.key(key, code, m) { glib::Propagation::Stop } else { glib::Propagation::Proceed }
        });
        self.window.add_controller(k);
    }
    fn key(self: &Rc<Self>, key: gdk::Key, code: u32, m: gdk::ModifierType) -> bool {
        use gdk::Key as K;
        use gdk::ModifierType as M;
        self.tab().slow.set(self.tab().slow.get() + 1);
        let (ctrl, alt, shift) = (m.contains(M::CONTROL_MASK), m.contains(M::ALT_MASK), m.contains(M::SHIFT_MASK));
        let focus = gtk::prelude::GtkWindowExt::focus(&self.window);
        let typing = focus.as_ref().is_some_and(|f| f.is::<gtk::Text>());
        // the keyboard may have wandered to the other side
        if let Some(t) = self.other().filter(|t| focus.as_ref().is_some_and(|f| f.is_ancestor(&t.root))) {
            self.activate(&t);
        }
        let in_files = focus.as_ref().is_some_and(|f| f.is_ancestor(&self.tab().root));
        if let Some(p) = &self.pick {
            let in_bar = focus.as_ref().is_some_and(|f| f.is_ancestor(&p.bar));
            if key == K::Escape && (!typing || in_bar) {
                self.window.close();
                return true;
            }
            // nothing is deleted, moved or opened aside from here
            let c = keys::letter(key, code);
            if ctrl && !alt && (matches!(c, Some('t' | ',' | '1'..='9')) || !typing && matches!(c, Some('x' | 'v' | 'z' | 'y')) || !typing && c == Some('a') && !matches!(p.req.kind, Kind::Open { many: true, .. })) {
                return true;
            }
            if !typing && matches!(key, K::Delete | K::KP_Delete) {
                return true;
            }
        }
        if ctrl && !alt {
            if key == K::Tab || key == K::ISO_Left_Tab {
                let n = self.tabs.borrow().len();
                self.select_tab((self.on.get() + if shift { n - 1 } else { 1 }) % n);
                return true;
            }
            // as in browsers
            if shift && matches!(key, K::Page_Up | K::Page_Down) {
                let (i, n) = (self.on.get(), self.tabs.borrow().len());
                self.move_tab(i, if key == K::Page_Up { i.saturating_sub(1) } else { (i + 1).min(n - 1) });
                self.draw_tabs();
                return true;
            }
            match key {
                K::plus | K::equal | K::KP_Add => self.zoom_by(1.),
                K::minus | K::KP_Subtract => self.zoom_by(-1.),
                K::_0 | K::KP_0 => self.ui().zoom.set_value(normal_zoom(&self.dir()) as f64),
                _ => {}
            }
            if matches!(key, K::plus | K::equal | K::KP_Add | K::minus | K::KP_Subtract | K::_0 | K::KP_0) {
                return true;
            }
            let Some(c) = keys::letter(key, code) else { return false };
            match (c, shift) {
                ('t', true) => self.reopen(),
                ('t', _) => self.blank_tab(),
                ('w', _) => self.close_tab(self.on.get()),
                ('f', true) => {
                    config::set(|c| c.search_inside = true);
                    self.ui().search.grab_focus();
                    if !self.tab().query.borrow().is_empty() {
                        self.tab().load(self, None);
                    }
                }
                ('f', _) => { self.ui().search.grab_focus(); }
                ('l', _) => self.edit_path(),
                (',', _) => dialogs::settings(self, ""),
                ('h', _) => self.toggle_hidden(),
                ('r', _) => self.tab().load(self, None),
                ('c', _) if !typing && self.in_archive() => work::copy_out(self, self.paths()),
                ('c', _) if !typing => work::put(self, self.paths(), false),
                ('x', _) if !typing && !self.in_trash() => work::put(self, self.paths(), true),
                ('v', _) if !typing && !self.in_trash() => work::paste(self),
                ('z', true) | ('y', _) if !typing => work::redo(self),
                ('z', _) if !typing => work::undo(self),
                ('n', true) if !self.in_trash() => work::new_folder(self),
                ('a', _) if !typing => { self.tab().sel.select_all(); }
                ('g', _) if !typing => {
                    let r = self.tab().root.clone();
                    tagging::choose(self, r.upcast_ref(), if rtl() { r.width() as f64 - 40. } else { 40. }, 60.)
                }
                ('1'..='9', _) => self.select_tab(c as usize - '1' as usize),
                _ => return false,
            }
            return true;
        }
        if alt {
            match key {
                K::Left => self.step(if rtl() { 1 } else { -1 }),
                K::Right => self.step(if rtl() { -1 } else { 1 }),
                K::Up => self.up(),
                K::Return | K::KP_Enter => {
                    let s = self.tab().selected();
                    dialogs::properties(self, &s.into_iter().next().unwrap_or_else(|| Entry::new(self.dir())));
                }
                _ => return false,
            }
            return true;
        }
        match key {
            K::F5 | K::F6 if shift && !typing => self.send(key == K::F5),
            K::F1 if self.pick.is_none() => dialogs::settings(self, "s_guide"),
            K::F3 if shift && self.pick.is_none() => self.compare(),
            K::F3 if self.pick.is_none() => self.split(),
            K::Tab if in_files && !typing && self.other().is_some() => {
                let t = self.other().unwrap();
                self.activate(&t);
                t.focus();
            }
            K::F5 => self.tab().load(self, None),
            K::Escape if typing && !focus.as_ref().is_some_and(|f| f.is_ancestor(&self.ui().search)) => return false,
            K::Escape if typing => {
                if self.ui().search.text().is_empty() {
                    self.tab().focus();
                    return false;
                }
                self.ui().search.set_text("");
                self.tab().focus();
            }
            K::Down | K::Return if typing && focus.as_ref().is_some_and(|f| f.is_ancestor(&self.ui().search)) => self.tab().focus(),
            _ if typing => return false,
            K::Escape if in_files => {
                self.tab().sel.unselect_all();
                work::drop_cut(self);
            }
            K::F2 if !self.in_trash() => self.tab().rename(self),
            K::Delete | K::KP_Delete if shift => work::delete(self, self.paths()),
            K::Delete | K::KP_Delete => work::trash(self, self.paths()),
            K::BackSpace => self.up(),
            K::Left | K::Right if in_files && !shift && self.tab().in_columns() => {
                if (key == K::Right) != rtl() { self.enter() } else if Self::chain(&self.dir()).len() > 1 { self.up() }
            }
            K::Return | K::KP_Enter if in_files && !shift && self.tab().sel.selection().size() > self.pick.is_some() as u64 => self.open_selected(),
            _ if in_files => match key.to_unicode() {
                Some(' ') => return self.tab().type_ahead(' ') || crate::look::open(self),
                Some(c) if !c.is_control() => return self.tab().type_ahead(c),
                _ => return false,
            },
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_tabs_are_left_out() {
        let v = |s: &str| s.chars().map(|c| PathBuf::from(format!("/{c}"))).collect::<Vec<_>>();
        assert_eq!(still_there(v("abc"), 2, &[true, true, true]), (v("abc"), 2));
        assert_eq!(still_there(v("abc"), 2, &[false, true, true]), (v("bc"), 1));
        assert_eq!(still_there(v("abc"), 2, &[true, true, false]), (v("ab"), 1));
        assert_eq!(still_there(v("abc"), 9, &[false; 3]), (vec![], 0));
    }
}
