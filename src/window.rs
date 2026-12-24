//! The main window: tabs, path bar, toolbar, sidebar, files, info panel.

use crate::config;
use crate::files::Entry;
use crate::i18n::{count, rtl, tr, trn};
use crate::icons::Glyph;
use crate::tab::{set_view, view_of, State, Tab};
use crate::ui::*;
use crate::{dialogs, format, icons, keys, sidebar, system, theme};
use gtk::prelude::*;
use gtk::{gdk, gio, glib, pango};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// The widgets, rebuilt as a whole when the language or a setting changes.
pub struct Ui {
    tabs: gtk::Box,
    back: gtk::Button,
    fwd: gtk::Button,
    up: gtk::Button,
    crumbs: gtk::Box,
    search: gtk::Entry,
    act: gtk::Box,
    stack: gtk::Stack,
    pub side: gtk::Box,
    pub side_scroll: gtk::ScrolledWindow,
    info: gtk::Box,
    info_scroll: gtk::ScrolledWindow,
    count: gtk::Label,
    free: gtk::Label,
    zoom: gtk::Scale,
    toast: gtk::Revealer,
    toast_text: gtk::Label,
}
pub struct Win {
    pub window: gtk::ApplicationWindow,
    ui: RefCell<Option<Rc<Ui>>>,
    tabs: RefCell<Vec<Rc<Tab>>>,
    on: Cell<usize>,
    closed: RefCell<Vec<PathBuf>>,
    toasts: Cell<u32>,
    info_stop: RefCell<Arc<AtomicBool>>,
    info_wait: Cell<bool>,
    quiet: Cell<bool>,
    narrow: Cell<bool>,
}

pub async fn space(p: PathBuf) -> Option<(u64, u64)> {
    let i = gio::File::for_path(p).query_filesystem_info_future("filesystem::free,filesystem::size", glib::Priority::DEFAULT).await.ok()?;
    let (f, s) = (i.attribute_uint64("filesystem::free"), i.attribute_uint64("filesystem::size"));
    (s > 0).then_some((f, s))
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
    crate::i18n::set(&config::get(|c| c.lang.clone()));
    CSS.with(|p| gtk::style_context_add_provider_for_display(d, p, gtk::STYLE_PROVIDER_PRIORITY_USER + 1));
    load_css();
}

impl Win {
    pub fn new(app: &gtk::Application, start: Vec<PathBuf>) -> Rc<Win> {
        let window = css(gtk::ApplicationWindow::new(app), "klasor");
        let ((a, b), max) = config::get(|c| (c.size, c.maximized));
        window.set_default_size(a, b);
        window.set_size_request(420, 320);
        if max {
            window.maximize();
        }
        window.set_icon_name(Some("io.github.idanbarir.Klasor"));
        let w = Rc::new(Win {
            window,
            ui: RefCell::default(),
            tabs: RefCell::default(),
            on: Cell::new(0),
            closed: RefCell::default(),
            toasts: Cell::new(0),
            info_stop: RefCell::default(),
            info_wait: Cell::new(false),
            quiet: Cell::new(false),
            narrow: Cell::new(a < 1060),
        });
        w.actions();
        w.keys();
        w.build();
        for p in if start.is_empty() { vec![glib::home_dir()] } else { start } {
            w.new_tab(p, true);
        }
        let me = w.clone();
        w.window.connect_close_request(move |x| {
            me.tab().save_widths();
            config::set(|c| {
                c.maximized = x.is_maximized();
                if !c.maximized {
                    c.size = (x.width(), x.height());
                }
            });
            me.tabs.borrow().iter().for_each(|t| t.close());
            me.info_stop.borrow().store(true, Ordering::Relaxed);
            glib::Propagation::Proceed
        });
        let me = Rc::downgrade(&w);
        system::watch_mounts(move || {
            if let Some(w) = me.upgrade() {
                sidebar::fill(&w);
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
        self.tabs.borrow()[self.on.get()].clone()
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
        let tabs = hbox(3);
        tabs.set_valign(gtk::Align::End);
        tabs.set_hexpand(false);
        let plus = css(button("plus", None, &format!("{} (Ctrl+T)", tr("new_tab")), me(|w| w.new_tab(glib::home_dir(), true))), "plus");
        plus.set_valign(gtk::Align::End);
        strip.append(&tabs);
        strip.append(&plus);
        strip.append(&spacer());
        let end = gtk::WindowControls::new(gtk::PackType::End);
        end.set_valign(gtk::Align::Center);
        strip.append(&end);
        let handle = gtk::WindowHandle::new();
        handle.set_child(Some(&strip));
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
        on_click(&crumbs, 1, move |_, _, _, _| w.edit_path());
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
        let sidebar = css(vbox(0), "side");
        sidebar.set_size_request(206, -1);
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
        main.append(&sep("sideline"));
        main.append(&stack);
        main.append(&info_scroll);

        let stat = css(hbox(16), "stat small");
        let count = name_label("");
        let free = label("");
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
        stat.append(&label(&trn("version", env!("CARGO_PKG_VERSION"))));
        stat.append(&free);
        stat.append(&zoom);

        let all = vbox(0);
        all.append(&nav);
        all.append(&act);
        all.append(&main);
        all.append(&stat);
        let toast = gtk::Revealer::new();
        toast.set_transition_type(gtk::RevealerTransitionType::Crossfade);
        toast.set_halign(gtk::Align::Center);
        toast.set_valign(gtk::Align::End);
        toast.set_margin_bottom(50);
        toast.set_can_target(false);
        let toast_text = gtk::Label::new(None);
        toast_text.set_ellipsize(pango::EllipsizeMode::Middle);
        let tb = css(hbox(0), "toast");
        tb.append(&toast_text);
        toast.set_child(Some(&tb));
        let over = gtk::Overlay::new();
        over.set_child(Some(&all));
        over.add_overlay(&toast);

        let ui = Rc::new(Ui { tabs, back, fwd, up, crumbs, search, act, stack, side, side_scroll, info, info_scroll, count, free, zoom, toast, toast_text });
        for t in self.tabs.borrow().iter() {
            if let Some(o) = &old {
                o.stack.remove(&t.root);
            }
            ui.stack.add_child(&t.root);
        }
        self.ui.replace(Some(ui));
        self.window.set_child(Some(&over));
        sidebar::accept_drops(self);
    }
    /// After any change of settings.
    pub fn apply(self: &Rc<Self>) {
        crate::i18n::set(&config::get(|c| c.lang.clone()));
        load_css();
        self.tab().save_widths();
        self.build();
        for t in self.tabs.borrow().iter() {
            t.build(self);
            t.show(self);
            t.redraw();
        }
        self.sync_actions();
        self.show_tab();
    }

    fn show_tab(self: &Rc<Self>) {
        let (ui, t) = (self.ui(), self.tab());
        ui.stack.set_visible_child(&t.root);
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
        ui.back.set_sensitive(t.at.get() > 0);
        ui.fwd.set_sensitive(t.at.get() + 1 < t.hist.borrow().len());
        ui.up.set_sensitive(dir.parent().is_some());
        self.draw_crumbs(&dir);
        self.window.set_title(Some(&system::title(&dir)));
        self.quiet.set(true);
        ui.zoom.set_value(view_of(&dir).zoom as f64);
        self.quiet.set(false);
        sidebar::fill(self);
        self.draw_actions();
        self.selection_changed();
        let l = ui.free.downgrade();
        glib::spawn_future_local(async move {
            if let (Some((f, _)), Some(l)) = (space(dir).await, l.upgrade()) {
                l.set_text(&trn("free", format::size(f)));
            }
        });
    }
    fn draw_tabs(self: &Rc<Self>) {
        let ui = self.ui();
        clear(&ui.tabs);
        for (i, t) in self.tabs.borrow().iter().enumerate() {
            let (d, name) = (t.dir(), system::title(&t.dir()));
            let b = css(hbox(0), "tab");
            let w = self.clone();
            let main = button(system::icon_of(&d), Some(&name), &d.to_string_lossy(), move || w.select_tab(i));
            describe(&main, &name);
            main.set_hexpand(true);
            main.set_size_request(if self.tabs.borrow().len() > 5 { 90 } else { 176 }, -1);
            if let Some(l) = main.child().and_then(|c| c.last_child()).and_downcast::<gtk::Label>() {
                l.set_width_chars(4);
                l.set_max_width_chars(4);
                l.set_halign(gtk::Align::Fill);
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
                    item("copy", tr("dup_tab"), "", go(|w, i| { let p = w.tabs.borrow()[i].dir(); w.new_tab(p, true) })),
                    item_if(!w.closed.borrow().is_empty(), "refresh", tr("reopen_tab"), "Ctrl+Shift+T", go(|w, _| w.reopen())),
                    Row::Sep,
                    item_if(many, "x", tr("close_tab"), "Ctrl+W", go(|w, i| w.close_tab(i))),
                    item_if(many, "x", tr("close_others"), "", go(|w, i| w.close_others(i))),
                ]);
            });
            ui.tabs.append(&b);
        }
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
    fn chain(p: &Path) -> Vec<PathBuf> {
        let mounts: Vec<PathBuf> = system::mounts().into_iter().map(|m| m.path).collect();
        let mut v = vec![];
        let mut p = Some(p);
        while let Some(x) = p {
            v.push(x.to_path_buf());
            if mounts.iter().any(|m| m == x) || matches!(system::place_of(x), Some("home" | "trash" | "disk")) {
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
            let b = button("", Some(&system::title(&p)), "", move || w.go(&p2));
            if i + 1 == n {
                b.add_css_class("bold");
            }
            ui.crumbs.append(&b);
        }
    }
    fn edit_path(self: &Rc<Self>) {
        let ui = self.ui();
        clear(&ui.crumbs);
        let e = gtk::Entry::new();
        e.set_has_frame(false);
        e.set_hexpand(true);
        describe(&e, tr("path_hint"));
        e.set_text(&self.dir().to_string_lossy());
        ui.crumbs.append(&e);
        e.grab_focus();
        let w = self.clone();
        e.connect_activate(move |e| {
            let p = system::typed_path(&e.text(), &w.dir());
            let w = w.clone();
            // canonical form, so that ".." and doubled slashes do not linger
            match p.canonicalize() {
                Ok(p) if p.is_dir() => glib::idle_add_local_once(move || { w.go(&p); w.tab().focus() }),
                Ok(p) if p.is_file() => glib::idle_add_local_once(move || w.go_to_file(&p)),
                _ => return w.toast(tr("no_path")),
            };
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
            if key == gdk::Key::Escape {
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

    fn draw_actions(self: &Rc<Self>) {
        let ui = self.ui();
        clear(&ui.act);
        let v = view_of(&self.dir());
        let any = !self.tab().sel.selection().is_empty();
        let slim = self.narrow.get();
        let b = |icon: &str, text: &str, key: &str, f: fn(&Rc<Win>)| {
            let w = self.clone();
            let tip = if key.is_empty() { text.to_string() } else { format!("{text} ({key})") };
            button(icon, (!slim).then_some(text), &tip, move || f(&w))
        };
        let copy = b("copy", tr("copy"), "Ctrl+C", |w| w.copy());
        copy.set_sensitive(any);
        ui.act.append(&copy);
        ui.act.append(&b("term", tr("terminal"), "", |w| w.terminal(&w.dir())));
        ui.act.append(&b("pin", tr("pin"), "", |w| sidebar::pin(w, &w.dir())));
        ui.act.append(&spacer());
        let s = b("sort", tr("sort"), "", |_| {});
        let w = self.clone();
        s.connect_clicked(move |b| w.sort_menu(b));
        ui.act.append(&s);
        ui.act.append(&sep("vsep"));
        for k in ["icons", "list", "details"] {
            let w = self.clone();
            let x = button(k, (!slim).then_some(tr(k)), tr(k), move || w.set_kind(k));
            if v.view == k {
                x.add_css_class("on");
            }
            ui.act.append(&x);
        }
        ui.act.append(&sep("vsep"));
        let i = b("info", tr("info"), "", |w| {
            config::set(|c| c.info = !c.info);
            w.draw_actions();
            w.selection_changed();
        });
        if config::get(|c| c.info) {
            i.add_css_class("on");
        }
        ui.act.append(&i);
        ui.act.append(&b("set", tr("settings"), "Ctrl+,", dialogs::settings));
    }
    fn set_kind(self: &Rc<Self>, k: &str) {
        let t = self.tab();
        t.save_widths();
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
            }
        };
        let mut r: Vec<Row> = ["name", "modified", "type", "size"].iter().map(|k| item(if v.sort == *k { "ok" } else { "" }, tr(k), "", set(Box::new(|v| (v.sort, v.desc) = (k.to_string(), matches!(*k, "modified" | "size")))))).collect();
        r.push(Row::Sep);
        for (d, k) in [(false, "asc"), (true, "desc")] {
            r.push(item(if v.desc == d { "ok" } else { "" }, tr(k), "", set(Box::new(move |v| v.desc = d))));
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
        if let Some(c) = ui.act.first_child() {
            c.set_sensitive(!s.is_empty());
        }
        self.info_stop.borrow().store(true, Ordering::Relaxed);
        ui.info_scroll.set_visible(config::get(|c| c.info) && self.window.width() != 0 && self.window.width() >= 820 || config::get(|c| c.info) && self.window.width() == 0);
        if !ui.info_scroll.is_visible() {
            return;
        }
        clear(&ui.info);
        if s.len() > 1 {
            let pv = css(vbox(0), "pv");
            pv.set_margin_bottom(12);
            let ic = icons::FileIcon::new(104);
            if s[0].is_dir { ic.set_dir() } else { ic.set_file(&s[0].ext(), None) }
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
        let one = s.into_iter().next().unwrap_or_else(|| Entry::new(t.dir()));
        self.info_stop.replace(dialogs::describe_entry(&ui.info, &one, true, self.window.scale_factor()));
        let w = self.clone();
        let b = css(button("", Some(tr("all_props")), "", move || dialogs::properties(&w, &one)), "lk");
        b.set_halign(gtk::Align::Start);
        b.set_margin_top(8);
        ui.info.append(&b);
    }
    pub fn toast(self: &Rc<Self>, t: &str) {
        let ui = self.ui();
        ui.toast_text.set_text(t);
        ui.toast.set_reveal_child(true);
        let n = self.toasts.get() + 1;
        self.toasts.set(n);
        let w = Rc::downgrade(self);
        glib::timeout_add_local_once(std::time::Duration::from_millis(3500), move || {
            if let Some(w) = w.upgrade().filter(|w| w.toasts.get() == n) {
                w.ui().toast.set_reveal_child(false);
            }
        });
    }

    // going places
    pub fn new_tab(self: &Rc<Self>, p: PathBuf, front: bool) {
        let t = Tab::new(p);
        self.ui().stack.add_child(&t.root);
        let w = Rc::downgrade(self);
        t.sel.connect_selection_changed(move |_, _, _| {
            if let Some(w) = w.upgrade() {
                w.selection_changed();
            }
        });
        self.tabs.borrow_mut().push(t.clone());
        t.build(self);
        t.load(self, None);
        if front || self.tabs.borrow().len() == 1 {
            self.on.set(self.tabs.borrow().len() - 1);
            self.show_tab();
        } else {
            self.draw_tabs();
        }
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
        t.close();
        self.closed.borrow_mut().push(t.dir());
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
        let t = self.tab();
        if t.dir() != p || !t.query.borrow().is_empty() {
            t.save_widths();
            if t.dir() != p {
                let i = t.at.get() + 1;
                let mut h = t.hist.borrow_mut();
                h.truncate(i);
                h.push(p.into());
                t.at.set(i);
            }
            self.arrive(&t, None);
        }
    }
    fn arrive(self: &Rc<Self>, t: &Rc<Tab>, select: Option<PathBuf>) {
        t.query.borrow_mut().clear();
        t.sel.unselect_all();
        t.build(self);
        t.load(self, select);
        let w = self.clone();
        glib::idle_add_local_once(move || w.show_tab());
    }
    fn go_to_file(self: &Rc<Self>, p: &Path) {
        let t = self.tab();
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
        if d.parent().is_some() {
            self.go_to_file(&d);
        }
    }
    fn search(self: &Rc<Self>, q: &str) {
        if self.quiet.get() {
            return;
        }
        let t = self.tab();
        t.query.replace(q.into());
        let (w, q, t) = (self.clone(), q.to_string(), t);
        // waits for a pause in the typing
        glib::timeout_add_local_once(std::time::Duration::from_millis(180), move || {
            if *t.query.borrow() == q {
                t.load(&w, None);
            }
        });
    }
    pub fn open_entry(self: &Rc<Self>, e: &Entry) {
        if e.is_dir {
            return self.go(&e.path);
        }
        match system::default_app(e) {
            Some(a) => {
                if !system::launch(&a, &[e.path.clone()], &WidgetExt::display(&self.window)) {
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
        let s = self.tab().selected();
        if let [e] = &s[..] {
            return self.open_entry(e);
        }
        for e in s.iter().take(20) {
            if e.is_dir { self.new_tab(e.path.clone(), false) } else { self.open_entry(e) }
        }
    }
    fn copy(self: &Rc<Self>) {
        let p: Vec<_> = self.tab().selected().into_iter().map(|e| e.path).collect();
        if !p.is_empty() {
            let _ = self.window.clipboard().set_content(Some(&system::file_list(&p)));
            self.toast(tr("copied"));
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
        let title = match system::default_app(&e).filter(|_| one && !e.is_dir) {
            Some(a) => trn("open_with_app", format::isolate(&a.display_name())),
            None => tr("open").into(),
        };
        let mut r = vec![item(if e.is_dir { "folder" } else { "open" }, title, "Enter", on(|w, _| w.open_selected()))];
        if e.is_dir {
            if has("open_tab") {
                r.push(item("plus", tr("open_tab"), "", on(|w, _| w.tab().selected().into_iter().filter(|e| e.is_dir).for_each(|e| w.new_tab(e.path, false)))));
            }
            if has("terminal") {
                r.push(item_if(one, "term", tr("terminal"), "", on(|w, e| w.terminal(&e.path))));
            }
        } else if has("open_with") {
            r.push(item_if(one, "open", tr("open_with"), "", on(dialogs::open_with)));
        }
        r.push(Row::Sep);
        r.push(item("copy", tr("copy"), "Ctrl+C", on(|w, _| w.copy())));
        if has("copy_path") {
            r.push(item_if(one, "link", tr("copy_path"), "", on(|w, e| w.copy_path(&e.path))));
        }
        if e.is_dir && has("pin") {
            r.push(item_if(one, "pin", tr("pin"), "", on(|w, e| sidebar::pin(w, &e.path))));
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
        let mut r = vec![];
        if has("terminal") {
            r.push(item("term", tr("terminal"), "", on(|w| w.terminal(&w.dir()))));
        }
        if has("copy_path") {
            r.push(item("link", tr("copy_path"), "", on(|w| w.copy_path(&w.dir()))));
        }
        if has("pin") {
            r.push(item("pin", tr("pin"), "", on(|w| sidebar::pin(w, &w.dir()))));
        }
        r.push(Row::Sep);
        r.push(item("ok", tr("select_all"), "Ctrl+A", on(|w| { w.tab().sel.select_all(); })));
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
        self.tabs.borrow().iter().for_each(|t| t.show(self));
    }

    /// Column choices in the header's own menu.
    fn actions(self: &Rc<Self>) {
        for k in ["modified", "type", "size", "details"] {
            let a = gio::SimpleAction::new_stateful(&format!("col-{k}"), None, &config::get(|c| c.column(k)).to_variant());
            let w = self.clone();
            a.connect_activate(move |a, _| {
                let on = !config::get(|c| c.column(k));
                config::set(|c| { c.columns.insert(k.into(), on); });
                a.set_state(&on.to_variant());
                let w = w.clone();
                glib::idle_add_local_once(move || {
                    let t = w.tab();
                    t.build(&w);
                    t.focus();
                });
            });
            self.window.add_action(&a);
        }
    }
    fn sync_actions(&self) {
        for k in ["modified", "type", "size", "details"] {
            if let Some(a) = self.window.lookup_action(&format!("col-{k}")).and_downcast::<gio::SimpleAction>() {
                a.set_state(&config::get(|c| c.column(k)).to_variant());
            }
        }
    }
    fn keys(self: &Rc<Self>) {
        let w = Rc::downgrade(self);
        self.window.connect_default_width_notify(move |x| {
            if let Some(w) = w.upgrade().filter(|w| w.ui.borrow().is_some() && !w.tabs.borrow().is_empty()) {
                let n = x.width().max(x.default_width()) < 1060;
                if w.narrow.replace(n) != n {
                    w.draw_actions();
                }
                w.selection_changed();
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
        let (ctrl, alt, shift) = (m.contains(M::CONTROL_MASK), m.contains(M::ALT_MASK), m.contains(M::SHIFT_MASK));
        let focus = gtk::prelude::GtkWindowExt::focus(&self.window);
        let typing = focus.as_ref().is_some_and(|f| f.is::<gtk::Text>());
        let in_files = focus.as_ref().is_some_and(|f| f.is_ancestor(&self.tab().root));
        if ctrl && !alt {
            if key == K::Tab || key == K::ISO_Left_Tab {
                let n = self.tabs.borrow().len();
                self.select_tab((self.on.get() + if shift { n - 1 } else { 1 }) % n);
                return true;
            }
            let Some(c) = keys::letter(key, code) else { return false };
            match (c, shift) {
                ('t', true) => self.reopen(),
                ('t', _) => self.new_tab(glib::home_dir(), true),
                ('w', _) => self.close_tab(self.on.get()),
                ('f', _) => { self.ui().search.grab_focus(); }
                ('l', _) => self.edit_path(),
                (',', _) => dialogs::settings(self),
                ('h', _) => self.toggle_hidden(),
                ('r', _) => self.tab().load(self, None),
                ('c', _) if !typing => self.copy(),
                ('a', _) if !typing => { self.tab().sel.select_all(); }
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
            K::F5 => self.tab().load(self, None),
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
            K::Escape if in_files => { self.tab().sel.unselect_all(); }
            K::BackSpace => self.up(),
            K::Return | K::KP_Enter if in_files && self.tab().selected().len() > 1 => self.open_selected(),
            _ if in_files => match key.to_unicode() {
                Some(c) if !c.is_control() => return self.tab().type_ahead(c),
                _ => return false,
            },
            _ => return false,
        }
        true
    }
}
