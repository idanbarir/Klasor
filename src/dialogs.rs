//! Settings, properties, and the small questions.

use crate::config::{self, list_end, Side};
use crate::files::{self, Entry};
use crate::i18n::{self, tr, trn};
use crate::icons::FileIcon;
use crate::pack::Kind;
use crate::ui::*;
use crate::window::Win;
use crate::{desktop, facts, format, pick, sidebar, system, theme, thumbs};
use gtk::prelude::*;
use gtk::{gio, glib, pango};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub fn rename_side(w: &Rc<Win>, k: usize) {
    let s = config::get(|c| c.side[k].clone());
    let head = s.heading.is_some();
    let d = Dialog::new(&w.window, tr(if head { "list_name" } else { "rename_side_title" }), 400);
    if !head {
        d.body.append(&css(wrap_label(tr("rename_side_note")), "dim"));
    }
    let e = gtk::Entry::new();
    e.set_text(&sidebar::label_of(&s));
    e.set_activates_default(true);
    d.body.append(&field(&e));
    let (w, e2) = (w.clone(), e.clone());
    d.go(tr("save"), move || {
        let t = e2.text().trim().to_string();
        config::set(|c| {
            let Some(s) = c.side.get_mut(k) else { return };
            if s.heading.is_none() {
                // an empty name goes back to the folder's own
                s.label = (!t.is_empty()).then_some(t);
            } else if !t.is_empty() && t != sidebar::label_of(s) {
                s.heading = Some(t);
            }
        });
        w.side_changed();
    });
    d.cancel();
    d.window.present();
    e.grab_focus();
}
pub fn new_list(w: &Rc<Win>, k: usize) {
    let d = Dialog::new(&w.window, tr("list_name"), 400);
    let e = gtk::Entry::new();
    e.set_text(tr("new_list"));
    e.set_activates_default(true);
    d.body.append(&field(&e));
    let (w, e2) = (w.clone(), e.clone());
    d.go(tr("save"), move || {
        let t = e2.text().trim().to_string();
        if !t.is_empty() {
            config::set(|c| c.side.insert(k.min(c.side.len()), Side::head(&t)));
            w.side_changed();
        }
    });
    d.cancel();
    d.window.present();
    e.grab_focus();
}
/// Name, kind and password of a new archive.
pub fn compress(w: &Rc<Win>, p: Vec<std::path::PathBuf>) {
    let Some(first) = p.first() else { return };
    let d = Dialog::new(&w.window, tr("compress_title"), 500);
    // one file lends its name; several, the folder they are in
    let name = match &p[..] {
        [x] if !x.is_dir() => x.file_stem(),
        [x] => x.file_name(),
        _ => first.parent().and_then(|d| d.file_name()),
    };
    d.body.append(&css(label(tr("name")), "bold"));
    let e = gtk::Entry::new();
    e.set_text(&name.map_or("archive".into(), |n| n.to_string_lossy()));
    e.set_activates_default(true);
    describe(&e, tr("name"));
    let ext = css(gtk::Label::new(None), "dim");
    let row = hbox(8);
    let f = field(&e);
    f.set_hexpand(true);
    row.append(&f);
    row.append(&ext);
    d.body.append(&row);
    let head = css(label(tr("ar_kind")), "bold");
    head.set_margin_top(10);
    d.body.append(&head);
    let kinds = hbox(6);
    let note = css(wrap_label(""), "dim small");
    note.set_width_chars(40);
    let lock = vbox(8);
    let l = css(label(tr("ar_password")), "bold");
    l.set_margin_top(10);
    lock.append(&l);
    let pw = gtk::PasswordEntry::new();
    pw.set_show_peek_icon(true);
    pw.set_activates_default(true);
    describe(&pw, tr("password"));
    lock.append(&pw);
    lock.append(&css(wrap_label(tr("ar_password_note")), "dim small"));
    let last = config::get(|c| c.pack.clone());
    let kind = Rc::new(Cell::new(Kind::ALL.into_iter().find(|k| k.ext() == last).unwrap_or(Kind::Zip)));
    let all: Rc<Vec<gtk::Button>> = Rc::new(Kind::ALL.iter().map(|k| css(gtk::Button::with_label(&k.ext().to_uppercase()), "seg")).collect());
    let show = {
        let (all, kind, ext, note, lock) = (all.clone(), kind.clone(), ext.clone(), note.clone(), lock.clone());
        move |k: Kind| {
            kind.set(k);
            for (b, x) in all.iter().zip(Kind::ALL) {
                if x == k { b.add_css_class("on") } else { b.remove_css_class("on") }
            }
            ext.set_text(&format::ltr(&format!(".{}", k.ext())));
            note.set_text(tr(match k {
                Kind::Zip => "ar_zip",
                Kind::SevenZ => "ar_7z",
                Kind::TarGz => "ar_gz",
                Kind::TarXz => "ar_xz",
                Kind::TarZst => "ar_zst",
            }));
            lock.set_visible(k == Kind::Zip);
        }
    };
    for (b, k) in all.iter().zip(Kind::ALL) {
        let s = show.clone();
        b.connect_clicked(move |_| s(k));
        kinds.append(b);
    }
    show(kind.get());
    d.body.append(&kinds);
    d.body.append(&note);
    d.body.append(&lock);
    let (w, e2) = (w.clone(), e.clone());
    d.go(tr("compress_btn"), move || {
        let k = kind.get();
        let end = format!(".{}", k.ext());
        let n = e2.text().trim().to_string();
        let n = n.strip_suffix(&end).unwrap_or(&n);
        if !crate::ops::valid_name(n) {
            return w.toast(tr("bad_name"));
        }
        config::set(|c| c.pack = k.ext().into());
        let key = Some(pw.text().to_string()).filter(|p| k == Kind::Zip && !p.is_empty());
        crate::work::compress(&w, p.clone(), format!("{n}{end}"), k, key);
    });
    d.cancel();
    d.window.present();
    e.grab_focus();
}
pub fn add_folder(w: &Rc<Win>, k: usize) {
    let mut r = pick::Request::new(pick::Kind::Open { many: true, dirs: true }, tr("choose_folder"));
    r.accept = Some(tr("add").into());
    r.dir = Some(w.dir());
    let win = w.clone();
    pick::ask_from(w.window.upcast_ref(), r, move |p| {
        config::set(|c| {
            let at = list_end(&c.side, k.min(c.side.len() - 1));
            c.side.splice(at..at, p.into_iter().map(Side::folder));
        });
        win.side_changed();
    });
}
pub fn color(w: &Rc<Win>, k: usize) {
    let s = config::get(|c| c.side[k].clone());
    let d = Dialog::new(&w.window, tr("color"), 420);
    d.body.append(&css(name_label(&sidebar::label_of(&s)), "dim"));
    let pick: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(s.color.clone()));
    let row = hbox(8);
    let all: Rc<RefCell<Vec<gtk::Button>>> = Rc::default();
    for n in std::iter::once(None).chain(theme::HUES.iter().map(|h| Some(h.0))) {
        let b = css(gtk::Button::new(), &format!("sw sw-{}", n.unwrap_or("none")));
        let tip = tr(n.unwrap_or("no_color"));
        b.set_tooltip_text(Some(tip));
        describe(&b, tip);
        if s.color.as_deref() == n {
            b.add_css_class("on");
        }
        let (p, a) = (pick.clone(), all.clone());
        b.connect_clicked(move |b| {
            a.borrow().iter().for_each(|x| x.remove_css_class("on"));
            b.add_css_class("on");
            p.replace(n.map(Into::into));
        });
        all.borrow_mut().push(b.clone());
        row.append(&b);
    }
    row.set_margin_top(8);
    row.set_margin_bottom(8);
    d.body.append(&row);
    let ck = |key: &str, on: bool| {
        let c = gtk::CheckButton::with_label(tr(key));
        c.set_active(on);
        c
    };
    let (a, b) = (ck("color_heading", !s.plain_heading), ck("color_icons", !s.plain_icons));
    if s.heading.is_some() {
        d.body.append(&a);
        d.body.append(&b);
    }
    let w = w.clone();
    d.go(tr("ok"), move || {
        config::set(|c| {
            if let Some(s) = c.side.get_mut(k) {
                s.color = pick.borrow().clone();
                s.plain_heading = !a.is_active();
                s.plain_icons = !b.is_active();
            }
        });
        w.side_changed();
    });
    d.cancel();
    d.window.present();
}

/// Picks the icon of a list or of one folder.
pub fn icon(w: &Rc<Win>, k: usize) {
    let s = config::get(|c| c.side[k].clone());
    let d = Dialog::new(&w.window, tr("icon"), 640);
    let top = hbox(12);
    // what is chosen now, beside the name it will stand next to
    let shown = vbox(0);
    shown.set_size_request(36, 36);
    shown.add_css_class("pickicon");
    top.append(&shown);
    let name = css(name_label(&sidebar::label_of(&s)), "bold");
    name.set_hexpand(true);
    top.append(&name);
    d.body.append(&top);
    let pick = Rc::new(Picker {
        usual: if s.heading.is_some() { "head".into() } else { s.id.clone().unwrap_or_else(|| "folder".into()) },
        now: RefCell::new(s.icon.clone()),
        folder: Cell::new(s.icon.as_deref().is_some_and(|i| i.starts_with("glyph:+"))),
        shown,
        find: gtk::Entry::new(),
        list: vbox(4),
        buttons: RefCell::default(),
        clouds: system::clouds(),
        system: system::icon_names(),
    });
    pick.find.set_placeholder_text(Some(tr("icon_find")));
    describe(&pick.find, tr("icon_find"));
    let bar = hbox(8);
    let f = css(hbox(4), "field");
    f.set_hexpand(true);
    let g = css(crate::icons::Glyph::new("search"), "dim");
    g.set_margin_start(6);
    f.append(&g);
    pick.find.set_hexpand(true);
    pick.find.set_has_frame(false);
    f.append(&pick.find);
    bar.append(&f);
    let kinds: Vec<gtk::Button> = [("icon_plain", false), ("icon_folder", true)]
        .into_iter()
        .map(|(t, on)| {
            let b = css(gtk::Button::with_label(tr(t)), "seg");
            if pick.folder.get() == on {
                b.add_css_class("on");
            }
            bar.append(&b);
            b
        })
        .collect();
    for (i, b) in kinds.iter().enumerate() {
        let (p, all) = (pick.clone(), kinds.clone());
        b.connect_clicked(move |_| {
            all.iter().enumerate().for_each(|(k, b)| if k == i { b.add_css_class("on") } else { b.remove_css_class("on") });
            p.on_folder(i == 1);
        });
    }
    d.body.append(&bar);
    let scroll = css(gtk::ScrolledWindow::new(), "framed");
    scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
    scroll.set_min_content_height(380);
    scroll.set_vexpand(true);
    for f in [gtk::Box::set_margin_top, gtk::Box::set_margin_bottom, gtk::Box::set_margin_start, gtk::Box::set_margin_end] {
        f(&pick.list, 10);
    }
    scroll.set_child(Some(&pick.list));
    d.body.append(&scroll);
    let (p, a) = (pick.clone(), scroll.vadjustment());
    pick.find.connect_changed(move |_| {
        a.set_value(0.);
        p.draw();
    });
    pick.draw();
    let now = s.icon.clone();
    pick.choose(now);
    let show = {
        let p = pick.clone();
        move |v: String| {
            if crate::icons::chosen(&v, 32).is_some() {
                p.choose(Some(v));
            }
        }
    };
    let other = css(hbox(8), "bt");
    let p = pick.clone();
    other.append(&button("", Some(tr("icon_none")), "", move || p.choose(None)));
    let (parent, sh) = (d.window.clone(), show.clone());
    other.append(&button("", Some(tr("icon_app")), "", move || app_icon(&parent, sh.clone())));
    let parent = d.window.clone();
    other.append(&button("", Some(tr("icon_file")), "", move || {
        let mut r = pick::Request::new(pick::Kind::Open { many: false, dirs: false }, tr("icon_file"));
        r.filters = vec![pick::Filter { name: tr("pictures").into(), rules: ["png", "svg", "jpg", "jpeg", "webp", "ico"].map(|e| (0, format!("*.{e}"))).into() }];
        let sh = show.clone();
        pick::ask_from(&parent, r, move |p| {
            if let Some(p) = p.first().and_then(|p| config::keep_icon(p)) {
                sh(format!("gicon:{}", p.to_string_lossy()));
            }
        });
    }));
    d.body.append(&other);
    let w = w.clone();
    d.go(tr("ok"), move || {
        let mut chosen = pick.now.borrow().clone();
        // an app's picture may move or vanish with the app, so a copy is kept
        if let Some(p) = chosen.as_deref().and_then(|v| v.strip_prefix("gicon:/")) {
            let p = std::path::PathBuf::from(format!("/{p}"));
            if !p.starts_with(glib::user_config_dir().join("klasor")) {
                chosen = config::keep_icon(&p).map(|p| format!("gicon:{}", p.to_string_lossy())).or(chosen);
            }
        }
        config::set(|c| {
            if let Some(s) = c.side.get_mut(k) {
                s.icon = chosen.clone();
            }
        });
        w.side_changed();
    });
    d.cancel();
    d.window.present();
}
struct Picker {
    /// The icon it has when none is chosen.
    usual: String,
    now: RefCell<Option<String>>,
    /// Symbols are shown on a folder.
    folder: Cell<bool>,
    shown: gtk::Box,
    find: gtk::Entry,
    list: gtk::Box,
    buttons: RefCell<Vec<(gtk::Button, Option<String>)>>,
    clouds: Vec<(&'static str, String)>,
    system: Vec<String>,
}
impl Picker {
    fn choose(&self, v: Option<String>) {
        for (b, x) in self.buttons.borrow().iter() {
            if *x == v { b.add_css_class("on") } else { b.remove_css_class("on") }
        }
        clear(&self.shown);
        if let Some(i) = v.as_deref().and_then(|v| crate::icons::chosen(v, 32)) {
            self.shown.append(&i);
        } else {
            self.shown.append(&crate::icons::Glyph::sized(&self.usual, 32));
        }
        self.now.replace(v);
    }
    fn on_folder(self: &Rc<Self>, on: bool) {
        self.folder.set(on);
        self.draw();
        let now = self.now.borrow().clone();
        // the symbol already chosen moves on or off the folder too
        let n = now.as_deref().and_then(|v| v.strip_prefix("glyph:")).map(|n| n.trim_start_matches('+').to_string());
        self.choose(n.map(|n| self.symbol(&n)).or(now));
    }
    fn symbol(&self, n: &str) -> String {
        // a folder on a folder says nothing
        let plus = if self.folder.get() && n != "folder" && n != "l/folder" { "+" } else { "" };
        format!("glyph:{plus}{n}")
    }
    fn group(self: &Rc<Self>, head: &str, icons: Vec<(Option<String>, String)>) {
        if icons.is_empty() {
            return;
        }
        let l = css(label(tr(head)), "bold");
        if self.list.first_child().is_some() {
            l.set_margin_top(12);
        }
        self.list.append(&l);
        let f = gtk::FlowBox::new();
        f.set_selection_mode(gtk::SelectionMode::None);
        f.set_max_children_per_line(24);
        f.set_min_children_per_line(6);
        f.set_halign(gtk::Align::Start);
        for (v, tip) in icons {
            let b = css(gtk::Button::new(), "pickicon");
            match &v {
                Some(v) => match crate::icons::chosen(v, 26) {
                    Some(i) => b.set_child(Some(&i)),
                    None => continue,
                },
                None => continue,
            }
            b.set_tooltip_text(Some(&tip));
            describe(&b, &tip);
            if *self.now.borrow() == v {
                b.add_css_class("on");
            }
            let (p, v2) = (Rc::downgrade(self), v.clone());
            b.connect_clicked(move |_| if let Some(p) = p.upgrade() { p.choose(v2.clone()) });
            self.buttons.borrow_mut().push((b.clone(), v));
            f.append(&b);
        }
        self.list.append(&f);
    }
    fn draw(self: &Rc<Self>) {
        clear(&self.list);
        self.buttons.borrow_mut().clear();
        let words = |n: &str| n.replace(['-', '_'], " ");
        let lib = |n: &str| (Some(self.symbol(&format!("l/{n}"))), words(n));
        let system = |n: &String| (Some(format!("gicon:{n}")), words(n));
        let q = self.find.text();
        if q.trim().is_empty() {
            let own: Vec<_> = crate::icons::PLACES.iter().map(|n| (Some(self.symbol(n)), match *n { "folder" => tr("i_folder"), "usb" => tr("i_usb"), "net" => tr("i_net"), "cloud" => tr("i_cloud"), n => tr(n) }.to_string())).collect();
            self.group("g_places0", own);
            // the folders of the desktop's own icon theme
            self.group("g_system", self.system.iter().filter(|n| system::is_place_icon(n) && system::has_picture(n)).take(90).map(system).collect());
            self.group("icon_clouds", self.clouds.iter().map(|(n, v)| (Some(v.clone()), n.to_string())).collect());
            for (g, n) in crate::symbols::groups() {
                self.group(g, n.map(lib).collect());
            }
            return;
        }
        let t = crate::symbols::terms(&q);
        let found = crate::symbols::search(&t);
        self.group("icon_plain", found.iter().take(160).map(|n| lib(n)).collect());
        self.group("icon_clouds", self.clouds.iter().filter(|(n, _)| crate::symbols::rank(&t, &n.to_lowercase(), &[]).is_some()).map(|(n, v)| (Some(v.clone()), n.to_string())).collect());
        let mut sys: Vec<_> = self.system.iter().filter_map(|n| Some((crate::symbols::rank(&t, &n.to_lowercase(), &[])?, n.len(), n))).collect();
        sys.sort();
        self.group("g_system", sys.into_iter().filter(|x| system::has_picture(x.2)).take(80).map(|x| system(x.2)).collect());
        if self.buttons.borrow().is_empty() {
            self.list.append(&css(wrap_label(tr("icon_nothing")), "dim"));
        }
    }
}
fn app_icon(parent: &gtk::Window, then: impl Fn(String) + 'static) {
    let d = Dialog::new(parent, tr("icon_app"), 420);
    let mut apps: Vec<_> = gio::AppInfo::all().into_iter().filter(|a| a.should_show()).filter_map(|a| Some((a.display_name().to_string(), a.icon()?))).collect();
    apps.sort_by_key(|a| a.0.to_lowercase());
    let find = gtk::Entry::new();
    find.set_activates_default(true);
    d.body.append(&field(&find));
    let list = gtk::ListBox::new();
    for (n, i) in &apps {
        let h = hbox(10);
        for f in [gtk::Box::set_margin_top, gtk::Box::set_margin_bottom, gtk::Box::set_margin_start, gtk::Box::set_margin_end] {
            f(&h, 6);
        }
        let ic = gtk::Image::from_gicon(i);
        ic.set_pixel_size(24);
        h.append(&ic);
        h.append(&name_label(n));
        list.append(&h);
    }
    let names: Vec<String> = apps.iter().map(|a| a.0.to_lowercase()).collect();
    let q = find.clone();
    list.set_filter_func(move |r| names.get(r.index() as usize).is_some_and(|n| n.contains(&q.text().trim().to_lowercase())));
    let l = list.clone();
    find.connect_changed(move |_| {
        l.invalidate_filter();
        // the first match is what Enter takes
        let first = (0..).map_while(|i| l.row_at_index(i)).find(|r| r.is_child_visible());
        l.select_row(first.as_ref());
    });
    list.select_row(list.row_at_index(0).as_ref());
    let s = css(gtk::ScrolledWindow::new(), "framed");
    s.set_min_content_height(300);
    s.set_hscrollbar_policy(gtk::PolicyType::Never);
    s.set_child(Some(&list));
    d.body.append(&s);
    d.go(tr("ok"), move || {
        if let Some(t) = list.selected_row().and_then(|r| gio::prelude::IconExt::to_string(&apps.get(r.index() as usize)?.1)) {
            then(format!("gicon:{t}"));
        }
    });
    d.cancel();
    d.window.present();
    find.grab_focus();
}

pub fn open_with(w: &Rc<Win>, e: &Entry) {
    let d = Dialog::new(&w.window, tr("open_with_title"), 460);
    d.body.append(&css(name_label(&format::name(&e.name, false, true)), "dim"));
    let ty = system::content_type(e);
    let cur = system::default_app(e);
    let mut good = gio::AppInfo::recommended_for_type(&ty);
    if let Some(c) = &cur {
        good.retain(|a| !a.equal(c));
        good.insert(0, c.clone());
    }
    let mut rest: Vec<_> = gio::AppInfo::all().into_iter().filter(|a| a.should_show() && !good.iter().any(|g| g.equal(a))).collect();
    rest.sort_by_key(|a| a.display_name().to_lowercase());
    let list = gtk::ListBox::new();
    let n = good.len();
    let apps: Vec<_> = good.into_iter().chain(rest).collect();
    for (i, a) in apps.iter().enumerate() {
        let h = hbox(10);
        h.set_margin_top(6);
        h.set_margin_bottom(6);
        h.set_margin_start(8);
        h.set_margin_end(8);
        let ic = gtk::Image::new();
        ic.set_pixel_size(24);
        if let Some(i) = a.icon() {
            ic.set_from_gicon(&i);
        }
        h.append(&ic);
        let l = name_label(&a.display_name());
        l.set_hexpand(true);
        h.append(&l);
        if cur.as_ref().is_some_and(|c| c.equal(a)) {
            h.append(&css(label(tr("default")), "dim small"));
        }
        list.append(&h);
        let _ = i;
    }
    list.set_header_func(move |r, _| {
        let key = match r.index() {
            0 if n > 0 => "suggested",
            i if i as usize == n => "all_apps",
            _ => return,
        };
        let l = css(label(tr(key)), "dim small bold");
        l.set_margin_top(8);
        l.set_margin_start(8);
        r.set_header(Some(&l));
    });
    list.select_row(list.row_at_index(0).as_ref());
    let s = css(gtk::ScrolledWindow::new(), "framed");
    s.set_min_content_height(300);
    s.set_hscrollbar_policy(gtk::PolicyType::Never);
    s.set_child(Some(&list));
    d.body.append(&s);
    let always = gtk::CheckButton::with_label(tr("always_use"));
    d.body.append(&always);
    let (win, p) = (w.clone(), e.path.clone());
    d.go(tr("open"), move || {
        let Some(a) = list.selected_row().and_then(|r| apps.get(r.index() as usize)) else { return };
        if always.is_active() {
            let _ = a.set_as_default_for_type(&ty);
        }
        if !system::launch(a, &[p.clone()], &WidgetExt::display(&win.window)) {
            win.toast(&trn("open_failed", format::isolate(&a.display_name())));
        }
    });
    d.cancel();
    d.window.present();
}

/// Name, kind and facts of one entry, filled in as they are found out.
/// Returns what to stop when the panel is no longer shown.
pub fn describe_entry(into: &gtk::Box, e: &Entry, big: bool, scale: i32) -> Arc<AtomicBool> {
    let stop = Arc::new(AtomicBool::new(false));
    let ic = FileIcon::new(if big { 104 } else { 64 });
    if e.is_dir { ic.set_dir() } else { ic.set_file(&e.ext(), None) }
    if thumbs::wanted(e) {
        let (i, e, px) = (ic.downgrade(), e.clone(), if big { 236 } else { 64 });
        glib::spawn_future_local(async move {
            if let (Some(t), Some(i)) = (thumbs::get(&e, px * scale).await, i.upgrade()) {
                i.set_size(if big { 160 } else { 64 });
                i.set_thumb(t);
            }
        });
    }
    let kind = tr(if e.is_dir { "k_folder" } else { format::kind(&e.ext()).key });
    let raw = if e.path.parent().is_none() { system::title(&e.path) } else { system::place_of(&e.path).map(|p| tr(p).to_string()).unwrap_or(format::name(&e.name, e.is_dir, true)) };
    // a short name in one piece starts where the lines below it do, also when
    // it runs the other way
    let long = raw.chars().count() > 18;
    let name = css(if long { wrap_label(&raw) } else { label(&raw) }, "title");
    name.set_halign(gtk::Align::Start);
    if long {
        name.set_lines(4);
        name.set_width_chars(14);
        name.set_ellipsize(pango::EllipsizeMode::End);
    }
    if big {
        let pv = css(vbox(0), "pv");
        ic.set_vexpand(true);
        pv.set_vexpand(false);
        pv.append(&ic);
        pv.set_margin_bottom(12);
        into.append(&pv);
        name.set_halign(gtk::Align::Start);
        into.append(&name);
        into.append(&css(name_label(kind), "dim"));
    } else {
        let h = hbox(14);
        h.append(&ic);
        let v = vbox(2);
        v.set_valign(gtk::Align::Center);
        v.append(&name);
        v.append(&css(name_label(kind), "dim"));
        h.append(&v);
        into.append(&h);
    }
    let rows = vbox(0);
    rows.set_margin_top(12);
    into.append(&rows);
    let facts_: Rc<RefCell<Vec<(u8, String, String)>>> = Rc::default();
    let put = {
        let (rows, f) = (rows.downgrade(), facts_.clone());
        move |n: u8, a: &str, b: String| {
            let Some(rows) = rows.upgrade() else { return };
            let mut f = f.borrow_mut();
            f.retain(|x| x.0 != n);
            f.push((n, a.into(), b));
            f.sort_by_key(|x| x.0);
            clear(&rows);
            rows.append(&facts(&f.iter().map(|x| (x.1.clone(), x.2.clone())).collect::<Vec<_>>()));
        }
    };
    let (style, hidden) = config::get(|c| (c.date.clone(), c.hidden));
    if e.mtime != 0 {
        put(3, tr("modified"), format::date(e.mtime, &style, true));
    }
    if let Some(p) = e.path.parent() {
        put(4, tr("location"), format::ltr(&p.to_string_lossy()));
    }
    if let Some((from, when)) = crate::ops::Ops::user().origin(&e.path) {
        if let Some(d) = from.parent() {
            put(5, tr("from"), format::ltr(&d.to_string_lossy()));
        }
        let t = glib::DateTime::from_iso8601(&when, Some(&glib::TimeZone::local()));
        if let Ok(t) = t {
            put(7, tr("when"), format::date(t.to_unix(), &style, true));
        }
    }
    if e.is_link {
        if let Ok(t) = std::fs::read_link(&e.path) {
            put(5, tr("link_to"), format::ltr(&t.to_string_lossy()));
        }
    }
    if e.is_dir {
        let (p, p2, put2, st) = (e.path.clone(), e.path.clone(), put.clone(), stop.clone());
        glib::spawn_future_local(async move {
            if let Some(n) = crate::pool::run(move || files::count(&p, hidden)).await.flatten() {
                put(1, tr("contains"), i18n::count("item1", "items", n));
            }
        });
        // the whole disk would keep the drive busy for minutes
        if e.path.components().count() > 2 || big {
            let quick = e.path != glib::home_dir() && e.path.parent().is_some();
            if quick {
                glib::spawn_future_local(async move {
                    let (tx, rx) = async_channel::bounded(1);
                    std::thread::spawn(move || tx.send_blocking(files::tree_size(&p2, &st)));
                    if let Ok(Some((s, _))) = rx.recv().await {
                        put2(2, tr("size"), format::size(s));
                    }
                });
            }
        }
    } else {
        put(2, tr("size"), format::size(e.size));
        if let Some(a) = system::default_app(e) {
            put(6, tr("opens_with"), a.display_name().into());
        }
        let e = e.clone();
        glib::spawn_future_local(async move {
            if let Some(f) = crate::pool::run(move || facts::read(&e)).await.flatten() {
                put(1, f.label(), f.text());
            }
        });
    }
    stop
}
pub fn properties(w: &Rc<Win>, e: &Entry) {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let d = Dialog::new(&w.window, tr("properties"), 460);
    let stop = describe_entry(&d.body, e, false, w.window.scale_factor());
    if let Ok(m) = std::fs::metadata(&e.path) {
        let mode = m.permissions().mode();
        let rwx: String = (0..9).rev().map(|i| if mode >> i & 1 == 1 { ['x', 'w', 'r'][i % 3] } else { '-' }).collect();
        let owner = std::fs::read_to_string("/etc/passwd").ok().and_then(|s| s.lines().find_map(|l| { let f: Vec<_> = l.split(':').collect(); (f.get(2)?.parse::<u32>().ok()? == m.uid()).then(|| f[0].to_string()) })).unwrap_or(m.uid().to_string());
        let g = facts(&[(tr("owner").into(), owner), (tr("permissions").into(), format::ltr(&format!("{rwx} ({:o})", mode & 0o777)))]);
        g.set_margin_top(8);
        d.body.append(&g);
    }
    d.window.connect_close_request(move |_| {
        stop.store(true, Ordering::Relaxed);
        glib::Propagation::Proceed
    });
    d.go(tr("close"), || {});
    if !e.is_dir {
        let (w, e, dw) = (w.clone(), e.clone(), d.window.clone());
        d.buttons.append(&button("", Some(tr("open_with")), "", move || {
            dw.close();
            open_with(&w, &e)
        }));
    }
    d.window.present();
}

const SECTIONS: &[&str] = &["s_look", "s_files", "s_mouse", "s_menu", "s_side", "s_apps", "s_about"];
/// Actions of the right-click menu that can be switched off.
pub const MENU: &[&str] = &["open_with", "open_tab", "terminal", "move_to", "copy_to", "extract", "compress", "pin", "copy_path", "delete_perm", "properties"];

struct Set {
    w: Rc<Win>,
    window: gtk::Window,
    title: gtk::Label,
    nav: gtk::Box,
    body: gtk::Box,
    at: Cell<usize>,
}
pub fn settings(w: &Rc<Win>) {
    let window = css(gtk::Window::new(), "klasor");
    window.set_transient_for(Some(&w.window));
    window.set_modal(true);
    window.set_default_size(780, 580);
    let h = gtk::HeaderBar::new();
    let title = css(name_label(""), "title");
    h.set_title_widget(Some(&title));
    window.set_titlebar(Some(&h));
    let (nav, body) = (css(vbox(2), "setnav"), vbox(0));
    nav.set_size_request(190, -1);
    for f in [gtk::Box::set_margin_top, gtk::Box::set_margin_bottom, gtk::Box::set_margin_start, gtk::Box::set_margin_end] {
        f(&body, 20);
    }
    let s = gtk::ScrolledWindow::new();
    s.set_hscrollbar_policy(gtk::PolicyType::Never);
    s.set_child(Some(&body));
    s.set_hexpand(true);
    let all = hbox(0);
    all.append(&nav);
    all.append(&s);
    window.set_child(Some(&all));
    esc(&window);
    let s = Rc::new(Set { w: w.clone(), window, title, nav, body, at: Cell::new(0) });
    s.draw();
    s.window.present();
}
impl Set {
    fn draw(self: &Rc<Self>) {
        self.window.set_direction(if i18n::rtl() { gtk::TextDirection::Rtl } else { gtk::TextDirection::Ltr });
        self.window.set_title(Some(tr("settings")));
        self.title.set_text(tr("settings"));
        clear(&self.nav);
        for (i, k) in SECTIONS.iter().enumerate() {
            let s = self.clone();
            let b = button("", Some(tr(k)), "", move || {
                s.at.set(i);
                s.later();
            });
            if i == self.at.get() {
                b.add_css_class("on");
            }
            self.nav.append(&b);
        }
        clear(&self.body);
        match SECTIONS[self.at.get()] {
            "s_look" => self.look(),
            "s_files" => self.files(),
            "s_mouse" => self.mouse(),
            "s_menu" => self.menu(),
            "s_apps" => self.apps(),
            "s_about" => self.about(),
            _ => self.side(),
        }
        gtk::prelude::GtkWindowExt::set_focus(&self.window, gtk::Widget::NONE);
    }
    /// Redraws after the current click has finished with its button.
    fn later(self: &Rc<Self>) {
        let s = self.clone();
        glib::idle_add_local_once(move || s.draw());
    }
    fn change(self: &Rc<Self>, f: impl FnOnce(&mut config::Config)) {
        config::set(f);
        self.w.apply();
        self.later();
    }
    fn heading(&self, t: &str) {
        let l = css(label(t), "bold");
        l.set_margin_bottom(6);
        if self.body.first_child().is_some() {
            l.set_margin_top(18);
        }
        self.body.append(&l);
    }
    fn seg(self: &Rc<Self>, head: &str, now: String, opts: &[(&'static str, &str)], set: fn(&mut config::Config, &str)) {
        self.heading(tr(head));
        let row = hbox(6);
        for (v, t) in opts {
            let (s, v) = (self.clone(), *v);
            let b = css(button("", Some(t), "", move || s.change(|c| set(c, v))), "seg");
            if now == v {
                b.add_css_class("on");
            }
            row.append(&b);
        }
        self.body.append(&row);
    }
    fn row(&self, t: &str, w: &impl IsA<gtk::Widget>) {
        let h = css(hbox(16), "setrow");
        let l = wrap_label(t);
        l.set_hexpand(true);
        h.append(&l);
        w.set_valign(gtk::Align::Center);
        describe(w.upcast_ref::<gtk::Widget>(), t);
        h.append(w);
        self.body.append(&h);
    }
    fn sw(self: &Rc<Self>, t: &str, on: bool, set: impl Fn(&mut config::Config, bool) + 'static) {
        let w = gtk::Switch::new();
        w.set_active(on);
        let s = self.clone();
        w.connect_active_notify(move |w| {
            config::set(|c| set(c, w.is_active()));
            s.w.apply();
        });
        self.row(t, &w);
    }
    fn drop(self: &Rc<Self>, t: &str, now: &str, opts: Vec<(String, String)>, set: fn(&mut config::Config, &str)) {
        let names: Vec<&str> = opts.iter().map(|o| o.1.as_str()).collect();
        let d = gtk::DropDown::from_strings(&names);
        d.set_selected(opts.iter().position(|o| o.0 == now).unwrap_or(0) as u32);
        let s = self.clone();
        d.connect_selected_notify(move |d| {
            if let Some(o) = opts.get(d.selected() as usize) {
                config::set(|c| set(c, &o.0));
                s.w.apply();
            }
        });
        self.row(t, &d);
    }
    fn look(self: &Rc<Self>) {
        let c = config::get(|c| c.clone());
        let langs: Vec<_> = i18n::LANGS.iter().enumerate().map(|(i, l)| (l.code, i18n::in_lang(i, "lang_name"))).collect();
        self.seg("s_lang", c.lang.clone(), &langs, |c, v| c.lang = v.into());
        self.seg("s_mode", c.mode.clone(), &[("auto", tr("s_auto")), ("light", tr("s_light")), ("dark", tr("s_dark"))], |c, v| c.mode = v.into());
        self.heading(tr("s_palette"));
        let row = hbox(6);
        for (p, ..) in theme::PALETTES {
            let s = self.clone();
            let b = css(gtk::Button::new(), "pal");
            let v = vbox(4);
            let chip = css(vbox(0), &format!("chip pal-{p}"));
            chip.set_size_request(76, 50);
            let f = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            f.set_size_request(26, 18);
            f.set_halign(gtk::Align::Center);
            f.set_valign(gtk::Align::End);
            f.set_vexpand(true);
            f.set_margin_bottom(7);
            chip.append(&f);
            chip.set_vexpand(false);
            v.append(&chip);
            let name = tr(&format!("p_{p}"));
            v.append(&gtk::Label::new(Some(name)));
            b.set_child(Some(&v));
            if c.palette == *p {
                b.add_css_class("on");
            }
            b.connect_clicked(move |_| s.change(|c| c.palette = p.to_string()));
            row.append(&b);
        }
        self.body.append(&row);
        self.seg("s_text", c.text.to_string(), &[("14", tr("s_small")), ("15", tr("s_normal")), ("17", tr("s_large"))], |c, v| c.text = v.parse().unwrap());
    }
    fn files(self: &Rc<Self>) {
        let c = config::get(|c| c.clone());
        self.seg("s_icons", c.icons.clone(), &[("label", tr("s_icons_label")), ("app", tr("s_icons_app"))], |c, v| c.icons = v.into());
        let gap = vbox(0);
        gap.set_size_request(-1, 12);
        self.body.append(&gap);
        let sample = glib::DateTime::from_local(2026, 12, 5, 12, 0, 0.).map_or(0, |d| d.to_unix());
        let dates = format::DATES.iter().map(|d| (d.to_string(), if *d == "rel" { tr("s_relative").into() } else { format::date(sample, d, false) })).collect();
        self.drop(tr("s_date"), &c.date, dates, |c, v| c.date = v.into());
        self.drop(tr("s_defview"), &c.default_view, ["details", "list", "icons"].map(|k| (k.into(), tr(k).into())).into(), |c, v| {
            c.default_view = v.into();
            // forget nothing the user set for a folder; only the shared view follows
            if let Some(x) = c.views.get_mut("*") {
                x.view = v.into();
            }
        });
        self.drop(tr("s_archives"), &c.archives, [("extract", "s_ar_extract"), ("look", "s_ar_look"), ("app", "s_ar_app")].map(|(k, t)| (k.into(), tr(t).into())).into(), |c, v| c.archives = v.into());
        self.sw(tr("s_tabs"), c.keep_tabs, |c, v| {
            c.keep_tabs = v;
            if !v {
                c.tabs.clear();
            }
        });
        self.sw(tr("s_perfolder"), c.per_folder, |c, v| c.per_folder = v);
        self.sw(tr("s_dirfirst"), c.dirs_first, |c, v| c.dirs_first = v);
        self.sw(tr("s_ext"), c.ext, |c, v| c.ext = v);
        self.sw(tr("s_hidden"), c.hidden, |c, v| c.hidden = v);
        self.sw(tr("s_info"), c.info, |c, v| c.info = v);
        self.heading(tr("s_cols"));
        for k in ["modified", "type", "size", "details"] {
            self.sw(tr(k), c.column(k), move |c, v| { c.columns.insert(k.into(), v); });
        }
    }
    fn about(self: &Rc<Self>) {
        let h = hbox(16);
        h.append(&crate::icons::logo(64, self.window.scale_factor()));
        let v = vbox(2);
        v.set_valign(gtk::Align::Center);
        v.append(&css(label("Klasor"), "title"));
        // can be marked and copied, for reporting a problem
        let n = label(&trn("ab_version", env!("CARGO_PKG_VERSION")));
        n.set_selectable(true);
        n.set_focusable(false);
        v.append(&n);
        h.append(&v);
        h.set_margin_bottom(14);
        self.body.append(&h);
        self.body.append(&wrap_label(tr("ab_what")));
        self.body.append(&wrap_label("© 2026 Idan Barir"));
        self.body.append(&css(wrap_label(tr("ab_license")), "dim"));
        let r = css(hbox(8), "bt");
        r.set_margin_top(14);
        for (t, path) in [("ab_site", ""), ("ab_news", "/releases"), ("ab_report", "/issues")] {
            let w = self.window.clone();
            r.append(&button("", Some(tr(t)), "", move || {
                gtk::UriLauncher::new(&format!("{}{path}", env!("CARGO_PKG_REPOSITORY"))).launch(Some(&w), gio::Cancellable::NONE, |_| ());
            }));
        }
        self.body.append(&r);
    }
    /// Klasor in place of the system's file manager.
    fn apps(self: &Rc<Self>) {
        self.body.append(&css(wrap_label(tr("a_help")), "dim"));
        let add = |t: &str, note: &str, on: bool, able: bool, f: fn(bool) -> Result<(), String>| {
            let w = gtk::Switch::new();
            w.set_active(on);
            w.set_sensitive(able);
            let s = self.clone();
            w.connect_active_notify(move |b| {
                if let Err(e) = f(b.is_active()) {
                    s.w.toast(&trn("a_failed", e));
                }
                s.later();
            });
            self.row(tr(t), &w);
            let n = css(wrap_label(tr(note)), "dim small");
            n.set_margin_bottom(6);
            self.body.append(&n);
        };
        add("a_folders", "a_folders_note", desktop::folders_on(), true, desktop::folders);
        let ready = desktop::picker_ready();
        add("a_picker", if ready { "a_picker_note" } else { "a_picker_off" }, desktop::picker_on(), ready, desktop::picker);
        add("a_more", "a_more_note", desktop::more_on(), ready && (desktop::picker_on() || desktop::more_on()), desktop::more);
    }
    fn mouse(self: &Rc<Self>) {
        let c = config::get(|c| c.clone());
        self.seg("s_click", c.click.clone(), &[("double", tr("s_double")), ("single", tr("s_single"))], |c, v| c.click = v.into());
        let gap = vbox(0);
        gap.set_size_request(-1, 12);
        self.body.append(&gap);
        self.sw(tr("s_slow"), c.slow_rename, |c, v| c.slow_rename = v);
        self.sw(tr("s_ask"), c.ask_trash, |c, v| c.ask_trash = v);
        let mut t = vec![("auto".to_string(), tr("s_termauto").to_string())];
        t.extend(system::terminals().into_iter().map(|(a, b)| (a.into(), b.into())));
        self.drop(tr("s_term"), &c.terminal, t, |c, v| c.terminal = v.into());
    }
    fn menu(self: &Rc<Self>) {
        let c = config::get(|c| c.clone());
        self.sw(tr("s_menuicons"), c.menu_icons, |c, v| c.menu_icons = v);
        self.sw(tr("s_menukeys"), c.menu_keys, |c, v| c.menu_keys = v);
        self.heading(tr("s_menushow"));
        for k in MENU {
            self.sw(tr(k), c.menu_has(k), move |c, v| { c.menu.insert(k.to_string(), v); });
        }
    }
    fn side(self: &Rc<Self>) {
        self.body.append(&wrap_label(tr("s_sidehelp")));
        let s = self.clone();
        let b = button("", Some(tr("s_sidereset")), "", move || s.change(|c| c.side = config::default_side()));
        let h = css(hbox(0), "bt");
        h.set_margin_top(16);
        h.append(&b);
        self.body.append(&h);
    }
}
