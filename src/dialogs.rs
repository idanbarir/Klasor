//! Settings, properties, and the small questions.

use crate::config::{self, list_end, Side};
use crate::files::{self, Entry};
use crate::i18n::{self, tr, trn};
use crate::icons::FileIcon;
use crate::pack::Kind;
use crate::ui::*;
use crate::window::Win;
use crate::{desktop, facts, format, pick, sidebar, system, theme, thumbs};
use crate::shot::Line;
use gtk::prelude::*;
use gtk::{gdk, gio, glib, pango};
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
    lock.append(&css(wrap_label(tr("ar_forgot")), "warn"));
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
/// New names for several files, shown before anything happens.
pub fn rename_many(w: &Rc<Win>, v: Vec<Entry>) {
    use crate::names::{self, How};
    let d = Dialog::new(&w.window, &trn("rn_title", format::group(v.len())), 680);
    let mode = Rc::new(Cell::new(0));
    let modes: Rc<Vec<gtk::Button>> = Rc::new(["rn_replace", "rn_add", "rn_new"].iter().map(|k| css(gtk::Button::with_label(tr(k)), "seg")).collect());
    let top = hbox(6);
    modes.iter().for_each(|b| top.append(b));
    d.body.append(&top);
    let entry = |name: &str| {
        let e = gtk::Entry::new();
        e.set_activates_default(true);
        describe(&e, tr(name));
        e
    };
    let pair = |a: (&str, &gtk::Entry), b: Option<(&str, &gtk::Entry)>| {
        let h = hbox(12);
        h.set_homogeneous(true);
        for (k, e) in [Some(a), b].into_iter().flatten() {
            let v = vbox(4);
            v.append(&css(label(tr(k)), "bold"));
            v.append(&field(e));
            h.append(&v);
        }
        h
    };
    let (find, with) = (entry("rn_find"), entry("rn_with"));
    let (before, after) = (entry("rn_before"), entry("rn_after"));
    let text = entry("rn_text");
    let case = gtk::CheckButton::with_label(tr("rn_case"));
    // right to left, GTK would walk these the wrong way round
    for (a, b) in [(&find, &with), (&before, &after)] {
        for (e, to, on) in [(a, b, gdk::Key::Tab), (b, a, gdk::Key::ISO_Left_Tab)] {
            let (k, to) = (gtk::EventControllerKey::new(), to.downgrade());
            k.set_propagation_phase(gtk::PropagationPhase::Capture);
            k.connect_key_pressed(move |_, key, _, _| match to.upgrade() {
                Some(to) if key == on => {
                    to.grab_focus();
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            });
            e.add_controller(k);
        }
    }
    let pages = [vbox(8), vbox(8), vbox(8)];
    pages[0].append(&pair(("rn_find", &find), Some(("rn_with", &with))));
    pages[0].append(&case);
    pages[1].append(&pair(("rn_before", &before), Some(("rn_after", &after))));
    pages[2].append(&pair(("rn_text", &text), None));
    for p in &pages {
        p.set_margin_top(8);
        d.body.append(p);
    }
    // things to put in: they are written in the user's language in between
    const PARTS: [(&str, &str); 5] = [("rn_n", names::NUMBER), ("rn_date", names::DATE), ("rn_taken", names::TAKEN), ("rn_today", names::TODAY), ("rn_name", names::NAME)];
    let last = Rc::new(RefCell::new(after.clone()));
    for e in [&before, &after, &text] {
        let (l, e2) = (last.clone(), e.downgrade());
        let f = gtk::EventControllerFocus::new();
        f.connect_enter(move |_| if let Some(e) = e2.upgrade() { l.replace(e); });
        e.add_controller(f);
    }
    let parts = hbox(6);
    let hint = css(label(tr("rn_put")), "dim");
    parts.append(&hint);
    let mut old_name = None;
    let photos = v.iter().any(|e| !e.is_dir && crate::shot::may_know(&e.ext()));
    for (k, _) in PARTS {
        let l = last.clone();
        let b = css(button("", Some(tr(k)), "", move || {
            let e = l.borrow().clone();
            let mut at = e.position();
            e.delete_selection();
            at = at.min(e.text().chars().count() as i32);
            e.insert_text(&format!("{{{}}}", tr(k)), &mut at);
            e.grab_focus_without_selecting();
            e.set_position(at);
        }), "seg");
        parts.append(&b);
        if k == "rn_taken" {
            b.set_tooltip_text(Some(tr("rn_taken_tip")));
            b.set_visible(photos);
        }
        old_name = Some(b);
    }
    d.body.append(&parts);
    let start = entry("rn_start");
    start.set_text("1");
    start.set_max_length(6);
    start.set_width_chars(5);
    start.set_input_purpose(gtk::InputPurpose::Digits);
    let from = hbox(8);
    from.append(&label(tr("rn_start")));
    let f = field(&start);
    f.set_hexpand(false);
    from.append(&f);
    let o = css(label(tr("rn_order")), "dim small");
    from.append(&o);
    d.body.append(&from);

    let store = gio::ListStore::new::<glib::BoxedAnyObject>();
    let fac = gtk::SignalListItemFactory::new();
    fac.connect_setup(|_, o| {
        let o = o.downcast_ref::<gtk::ListItem>().unwrap();
        o.set_activatable(false);
        o.set_focusable(false);
        let h = hbox(8);
        let half = || {
            let l = name_label("");
            l.set_ellipsize(pango::EllipsizeMode::Middle);
            l.set_hexpand(true);
            l.set_width_chars(8);
            l
        };
        let (a, b, why) = (css(half(), "dim"), half(), css(name_label(""), "warn small"));
        let sides = hbox(18);
        sides.set_homogeneous(true);
        sides.set_hexpand(true);
        let n = hbox(8);
        n.append(&css(crate::icons::Glyph::sized(if crate::i18n::rtl() { "back" } else { "fwd" }, 13), "dim"));
        n.append(&b);
        n.append(&why);
        sides.append(&a);
        sides.append(&n);
        h.append(&sides);
        o.set_child(Some(&h));
    });
    type Line = (String, String, Option<names::Clash>);
    fac.connect_bind(|_, o| {
        let o = o.downcast_ref::<gtk::ListItem>().unwrap();
        let x = o.item().and_downcast::<glib::BoxedAnyObject>().unwrap();
        let (old, new, clash) = &*x.borrow::<Line>();
        let sides = o.child().and_then(|h| h.first_child()).unwrap();
        let a = sides.first_child().and_downcast::<gtk::Label>().unwrap();
        let why = sides.last_child().and_then(|n| n.last_child()).and_downcast::<gtk::Label>().unwrap();
        let b = why.prev_sibling().and_downcast::<gtk::Label>().unwrap();
        a.set_text(&format::isolate(old));
        b.set_text(&format::isolate(new));
        for (c, on) in [("bold", old != new), ("dim", old == new)] {
            if on { b.add_css_class(c) } else { b.remove_css_class(c) }
        }
        why.set_visible(clash.is_some());
        why.set_text(clash.map_or("", |c| tr(match c {
            names::Clash::Bad => "f_name",
            names::Clash::Taken => "f_taken",
            names::Clash::Twice => "rn_twice",
        })));
    });
    let lv = css(gtk::ListView::new(Some(gtk::NoSelection::new(Some(store.clone()))), Some(fac)), "names");
    describe(&lv, tr("rn_preview"));
    let sc = css(gtk::ScrolledWindow::new(), "framed");
    sc.set_child(Some(&lv));
    sc.set_vexpand(true);
    sc.set_min_content_height(250);
    sc.set_margin_top(6);
    d.body.append(&sc);
    let sum = css(label(""), "dim");
    d.body.append(&sum);

    let v = Rc::new(v);
    // names already in those folders, read aside so that nothing waits
    let taken: Rc<RefCell<std::collections::HashSet<std::path::PathBuf>>> = Rc::default();
    // when each photo was taken, also read aside; None until that is done
    let times: Rc<RefCell<Option<Vec<Option<i64>>>>> = Rc::new(RefCell::new((!photos).then(Vec::new)));
    let result: Rc<RefCell<Vec<(std::path::PathBuf, String)>>> = Rc::default();
    let go: Rc<RefCell<Option<gtk::Button>>> = Rc::default();
    let show: Rc<dyn Fn()> = {
        let (find, with, before, after, text, case, start) = (find.clone(), with.clone(), before.clone(), after.clone(), text.clone(), case.clone(), start.clone());
        let (v, taken, times, result, go, mode, from) = (v.clone(), taken.clone(), times.clone(), result.clone(), go.clone(), mode.clone(), from.clone());
        Rc::new(move || {
            let get = |e: &gtk::Entry| PARTS.iter().fold(e.text().to_string(), |s, (k, t)| s.replace(&format!("{{{}}}", tr(k)), t));
            let how = match mode.get() {
                0 => How::Replace { find: find.text().into(), with: with.text().into(), case: case.is_active() },
                1 => How::Add { before: get(&before), after: get(&after) },
                _ => How::New { text: get(&text) },
            };
            from.set_visible(match &how {
                How::Replace { .. } => false,
                How::Add { before, after } => before.contains(names::NUMBER) || after.contains(names::NUMBER),
                How::New { .. } => true,
            });
            let old: Vec<names::Old> = v.iter().enumerate().map(|(i, e)| names::Old { name: &e.name, is_dir: e.is_dir, mtime: e.mtime, taken: times.borrow().as_ref().and_then(|t| *t.get(i)?) }).collect();
            let wait = times.borrow().is_none() && match &how {
                How::Replace { .. } => false,
                How::Add { before, after } => before.contains(names::TAKEN) || after.contains(names::TAKEN),
                How::New { text } => text.contains(names::TAKEN),
            };
            let new = names::plan(&old, &how, start.text().trim().parse().unwrap_or(1));
            let all: Vec<_> = v.iter().map(|e| e.path.clone()).zip(new).collect();
            let bad = names::clashes(&all, |_, to| taken.borrow().contains(to));
            let items: Vec<glib::BoxedAnyObject> = v.iter().zip(&all).zip(&bad).map(|((e, (_, n)), c)| glib::BoxedAnyObject::new((e.name.clone(), n.clone(), *c))).collect();
            store.splice(0, store.n_items(), &items);
            let (n, b) = (v.iter().zip(&all).filter(|(e, a)| e.name != a.1).count(), bad.iter().flatten().count());
            sum.set_text(&if b > 0 { crate::i18n::count("rn_bad1", "rn_bad", b) } else if n == 0 { tr("rn_sum0").into() } else { crate::i18n::count("rn_sum1", "rn_sum", n) });
            if b > 0 { sum.add_css_class("warn") } else { sum.remove_css_class("warn") }
            if let Some(g) = &*go.borrow() {
                g.set_sensitive(n > 0 && b == 0 && !wait);
            }
            result.replace(all);
        })
    };
    let turn = {
        let (modes, pages, mode, show, parts, last) = (modes.clone(), pages.clone(), mode.clone(), show.clone(), parts.clone(), last.clone());
        let (find, after, text) = (find.clone(), after.clone(), text.clone());
        move |k: usize| {
            mode.set(k);
            for (i, (b, p)) in modes.iter().zip(&pages).enumerate() {
                if i == k { b.add_css_class("on") } else { b.remove_css_class("on") }
                p.set_visible(i == k);
            }
            parts.set_visible(k > 0);
            // adding keeps the old name anyway
            if let Some(b) = &old_name {
                b.set_visible(k == 2);
            }
            let e = [&find, &after, &text][k];
            if k > 0 {
                last.replace(e.clone());
            }
            e.grab_focus();
            show();
        }
    };
    for (i, b) in modes.iter().enumerate() {
        let t = turn.clone();
        b.connect_clicked(move |_| t(i));
    }
    for e in [&find, &with, &before, &after, &text, &start] {
        let s = show.clone();
        e.connect_changed(move |_| s());
    }
    let s = show.clone();
    case.connect_toggled(move |_| s());
    let (w2, r) = (w.clone(), result);
    d.go(tr("rename"), move || crate::work::rename_all(&w2, r.take()));
    go.replace(d.buttons.last_child().and_downcast());
    d.cancel();
    turn(0);
    let dirs: std::collections::HashSet<_> = v.iter().filter_map(|e| e.path.parent().map(|p| p.to_path_buf())).collect();
    let (alive, show2) = (d.window.downgrade(), show.clone());
    glib::spawn_future_local(async move {
        let all = crate::pool::run(move || dirs.iter().filter_map(|d| std::fs::read_dir(d).ok()).flatten().flatten().map(|e| e.path()).collect()).await;
        if let (Some(a), Some(_)) = (all, alive.upgrade()) {
            taken.replace(a);
            show();
        }
    });
    if photos {
        let (all, show, alive) = (v.iter().map(|e| (e.path.clone(), e.ext())).collect::<Vec<_>>(), show2, d.window.downgrade());
        glib::spawn_future_local(async move {
            let t = crate::pool::run(move || all.iter().map(|(p, x)| crate::shot::taken(p, x)).collect()).await;
            if alive.upgrade().is_some() {
                times.replace(Some(t.unwrap_or_default()));
                show();
            }
        });
    }
    d.window.present();
    find.grab_focus();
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
/// The icon and the colour of a list or of one folder. Each can be changed
/// without the other.
pub fn look(w: &Rc<Win>, k: usize) {
    let s = config::get(|c| c.side[k].clone());
    let usual = if s.heading.is_some() { "head".into() } else { s.id.clone().unwrap_or_else(|| "folder".into()) };
    let ck = |key: &str, on: bool| {
        let c = gtk::CheckButton::with_label(tr(key));
        c.set_active(on);
        c
    };
    let (a, b) = (ck("color_heading", !s.plain_heading), ck("color_icons", !s.plain_icons));
    let more = vbox(4);
    if s.heading.is_some() {
        more.append(&a);
        more.append(&b);
    }
    let w = w.clone();
    let parent = w.window.clone();
    pick_look(parent.upcast_ref(), &sidebar::label_of(&s), &usual, s.icon.clone(), true, Some((s.color.clone(), more)), move |i, color| {
        config::set(|c| {
            if let Some(s) = c.side.get_mut(k) {
                s.icon = i;
                s.color = color;
                s.plain_heading = !a.is_active();
                s.plain_icons = !b.is_active();
            }
        });
        w.side_changed();
    });
}

/// The colours to choose from, and one that the user mixes.
pub fn colors(now: Option<String>, then: impl Fn(Option<String>) + Clone + 'static) -> gtk::Box {
    let row = hbox(8);
    let all: Rc<RefCell<Vec<gtk::Widget>>> = Rc::default();
    let mark = {
        let all = all.clone();
        move |b: &gtk::Widget| {
            all.borrow().iter().for_each(|x| x.remove_css_class("on"));
            b.add_css_class("on");
        }
    };
    for n in std::iter::once(None).chain(theme::HUES.iter().map(|h| Some(h.0))) {
        let b = css(gtk::Button::new(), &format!("sw sw-{}", n.unwrap_or("none")));
        let tip = tr(n.unwrap_or("no_color"));
        b.set_tooltip_text(Some(tip));
        describe(&b, tip);
        if now.as_deref() == n {
            b.add_css_class("on");
        }
        let (mark, then) = (mark.clone(), then.clone());
        b.connect_clicked(move |b| {
            mark(b.upcast_ref());
            then(n.map(Into::into));
        });
        all.borrow_mut().push(b.clone().upcast());
        row.append(&b);
    }
    let c = gtk::ColorDialog::new();
    c.set_with_alpha(false);
    c.set_title(tr("own_color"));
    let own = css(gtk::ColorDialogButton::new(Some(c)), "ownsw");
    own.set_tooltip_text(Some(tr("own_color")));
    describe(&own, tr("own_color"));
    own.set_valign(gtk::Align::Center);
    own.set_margin_start(4);
    match now.as_deref().filter(|c| c.starts_with('#')).and_then(|c| gtk::gdk::RGBA::parse(c).ok()) {
        Some(c) => {
            own.set_rgba(&c);
            own.add_css_class("on");
        }
        None => own.set_rgba(&gtk::gdk::RGBA::new(0.55, 0.45, 0.35, 1.)),
    }
    all.borrow_mut().push(own.clone().upcast());
    own.connect_rgba_notify(move |b| {
        mark(b.upcast_ref());
        let c = b.rgba();
        then(Some(theme::hex([c.red(), c.green(), c.blue()].map(|v| v as f64))));
    });
    row.append(&own);
    let l = css(label(tr("other_color")), "dim small");
    l.set_valign(gtk::Align::Center);
    row.append(&l);
    row.set_margin_top(8);
    row.set_margin_bottom(8);
    row
}

/// Lets the user choose among all icons. `usual` is the one for none, and
/// `folders` offers symbols on a folder too.
pub fn pick_icon(parent: &gtk::Window, name: &str, usual: &str, now: Option<String>, folders: bool, then: impl Fn(Option<String>) + 'static) {
    pick_look(parent, name, usual, now, folders, None, move |i, _| then(i));
}
/// The same, with a colour too if there is one now or could be. What is in
/// the box stands below the colours.
fn pick_look(parent: &gtk::Window, name: &str, usual: &str, now: Option<String>, folders: bool, color: Option<(Option<String>, gtk::Box)>, then: impl Fn(Option<String>, Option<String>) + 'static) {
    let d = Dialog::new(parent, tr(if color.is_some() { "look_title" } else { "icon" }), 640);
    let top = hbox(12);
    // what is chosen now, beside the name it will stand next to
    let shown = vbox(0);
    shown.set_size_request(36, 36);
    shown.add_css_class("pickicon");
    top.append(&shown);
    let name = css(name_label(name), "bold");
    name.set_hexpand(true);
    top.append(&name);
    d.body.append(&top);
    let pick = Rc::new(Picker {
        usual: usual.into(),
        now: RefCell::new(now.clone()),
        color: RefCell::new(color.as_ref().and_then(|c| c.0.clone())),
        folder: Cell::new(now.as_deref().is_some_and(|i| i.starts_with("glyph:+"))),
        shown,
        find: gtk::Entry::new(),
        list: vbox(4),
        buttons: RefCell::default(),
        clouds: system::clouds(),
        system: system::icon_names(),
    });
    let tall = if color.is_some() { 320 } else { 380 };
    if let Some((c, more)) = color {
        let p = pick.clone();
        d.body.append(&colors(c, move |c| {
            theme::try_color(c.as_deref());
            p.color.replace(c);
            let now = p.now.borrow().clone();
            p.choose(now);
        }));
        if more.first_child().is_some() {
            d.body.append(&more);
        }
    }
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
            if folders {
                bar.append(&b);
            }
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
    scroll.set_min_content_height(tall);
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
    d.go(tr("ok"), move || {
        let mut chosen = pick.now.borrow().clone();
        // an app's picture may move or vanish with the app, so a copy is kept
        if let Some(p) = chosen.as_deref().and_then(|v| v.strip_prefix("gicon:/")) {
            let p = std::path::PathBuf::from(format!("/{p}"));
            if !p.starts_with(glib::user_config_dir().join("klasor")) {
                chosen = config::keep_icon(&p).map(|p| format!("gicon:{}", p.to_string_lossy())).or(chosen);
            }
        }
        then(chosen, pick.color.borrow().clone());
    });
    d.cancel();
    d.window.present();
}
struct Picker {
    /// The icon it has when none is chosen.
    usual: String,
    now: RefCell<Option<String>>,
    color: RefCell<Option<String>>,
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
        let i = v.as_deref().and_then(|v| crate::icons::chosen(v, 32)).unwrap_or_else(|| crate::icons::Glyph::sized(&self.usual, 32).upcast());
        if let Some(c) = &*self.color.borrow() {
            i.add_css_class(&theme::hue(c));
        }
        self.shown.append(&i);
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
        if !system::launch(a, std::slice::from_ref(&p), &WidgetExt::display(&win.window)) {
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
    if e.vault { ic.set_vault() } else if e.is_dir { ic.set_dir() } else { ic.set_file(&e.ext(), None) }
    if thumbs::wanted(e) {
        let (i, e, px) = (ic.downgrade(), e.clone(), if big { 236 } else { 64 });
        glib::spawn_future_local(async move {
            if let (Some(t), Some(i)) = (thumbs::get(&e, px * scale).await, i.upgrade()) {
                i.set_size(if big { 160 } else { 64 });
                i.set_thumb(t);
            }
        });
    } else if !e.is_dir && big && format::kind(&e.ext()).key == "k_audio" {
        let (i, e) = (ic.downgrade(), e.clone());
        glib::spawn_future_local(async move {
            if let (Some(t), Some(i)) = (thumbs::cover(&e, 160 * scale).await, i.upgrade()) {
                i.set_size(160);
                i.set_thumb(t);
            }
        });
    }
    let kind = tr(e.kind());
    let raw = if e.path.parent().is_none() || system::mounts().iter().any(|m| m.path == e.path) || config::get(|c| c.servers.iter().any(|s| s.path.as_ref() == Some(&e.path))) { system::title(&e.path) } else { system::place_of(&e.path).map(|p| tr(p).to_string()).unwrap_or(format::name(&e.name, e.is_dir, true)) };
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
    // where the system keeps its servers says nothing
    // an open vault is where its encrypted folder is
    let place = crate::vault::behind(&e.path).unwrap_or(e.path.clone());
    if let Some(p) = place.parent().filter(|p| p.file_name() != Some(std::ffi::OsStr::new("gvfs"))) {
        put(4, tr("location"), system::shown(p));
    }
    if !crate::tags::words(&e.tags).is_empty() {
        put(8, tr("tags"), crate::tags::words(&e.tags));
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
            let quick = e.path != glib::home_dir() && e.path.parent().is_some() && !system::is_far(&e.path);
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
            if let Some((f, more)) = crate::pool::run(move || (facts::read(&e), crate::shot::read(&e))).await {
                if let Some(f) = f {
                    put(1, f.label(), f.text());
                }
                for (i, l) in more.into_iter().enumerate() {
                    match l {
                        Line::Taken(t) => put(20, tr("ph_taken"), format::date(t, &style, true)),
                        Line::Text(k, s) => put(21 + i as u8, tr(k), s),
                    }
                }
            }
        });
    }
    stop
}
pub fn properties(w: &Rc<Win>, e: &Entry) {
    if system::is_list(&e.path) {
        return;
    }
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let d = Dialog::new(&w.window, tr("properties"), 460);
    let stop = describe_entry(&d.body, e, false, w.window.scale_factor());
    if let Ok(m) = std::fs::metadata(&e.path) {
        let mode = m.permissions().mode();
        let g = facts(&[(tr("owner").into(), system::owner(m.uid())), (tr("permissions").into(), format::ltr(&format!("{} ({:o})", format::mode(mode), mode & 0o777)))]);
        g.set_hexpand(true);
        let line = hbox(10);
        line.set_margin_top(8);
        line.append(&g);
        d.body.append(&line);
        // SAFETY: only asks who runs this program.
        let mine = m.uid() == unsafe { libc::getuid() };
        // a link is asked about where it leads
        let real = e.path.canonicalize().unwrap_or(e.path.clone());
        if !system::is_far(&real) && crate::ops::Ops::user().risk(&real) != crate::ops::Risk::Never {
            if mine {
                let (w, dw, is_dir) = (w.clone(), d.window.clone(), m.is_dir());
                let b = css(button("", Some(tr("pm_change")), "", move || {
                    dw.close();
                    access(&w, real.clone(), mode, is_dir)
                }), "seg");
                b.set_valign(gtk::Align::End);
                line.append(&b);
            } else {
                d.body.append(&css(wrap_label(tr("pm_not_mine")), "dim small"));
            }
        }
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
    // a moment for the facts to arrive, so that the window opens in its full height
    glib::timeout_add_local_once(std::time::Duration::from_millis(90), move || d.window.present());
}

/// Who may read and change it, and whether it runs as a program.
fn access(w: &Rc<Win>, p: std::path::PathBuf, mode: u32, is_dir: bool) {
    let d = Dialog::new(&w.window, tr("permissions"), 460);
    d.body.append(&css(name_label(&format::isolate(&p.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned()))), "bold"));
    let g = gtk::Grid::new();
    g.set_row_spacing(8);
    g.set_column_spacing(14);
    g.set_margin_top(6);
    let now = move |i: usize| match mode >> (6 - i * 3) & 6 { 6 => 2, 4 => 1, _ => 0 };
    let all: Vec<gtk::DropDown> = ["pm_owner", "pm_group", "pm_others"].iter().enumerate().map(|(i, k)| {
        let l = css(label(tr(k)), "dim");
        g.attach(&l, 0, i as i32, 1, 1);
        // whoever owns it keeps at least the right to read it
        let opts: &[&str] = &[tr("pm_none"), tr("pm_read"), tr("pm_write")][usize::from(i == 0 && now(0) > 0)..];
        let c = gtk::DropDown::from_strings(opts);
        c.set_selected((now(i) - (3 - opts.len())) as u32);
        c.set_hexpand(true);
        describe(&c, tr(k));
        g.attach(&c, 1, i as i32, 1, 1);
        c
    }).collect();
    let extra = gtk::CheckButton::with_label(tr(if is_dir { "pm_deep" } else { "pm_run" }));
    extra.set_active(!is_dir && mode & 0o100 != 0);
    g.attach(&extra, 0, 3, 2, 1);
    d.body.append(&g);
    let get = {
        let (all, extra) = (all.clone(), extra.clone());
        move || {
            let new: Vec<usize> = all.iter().map(|c| c.selected() as usize + 3 - c.model().map_or(3, |m| m.n_items() as usize)).collect();
            let deep = is_dir && extra.is_active();
            let mut g = crate::ops::Grant::default();
            for i in 0..3 {
                // for what is inside, all three count
                g.who[i] = (deep || new[i] != now(i)).then_some(new[i] as u8);
            }
            g.run = (!is_dir && extra.is_active() != (mode & 0o100 != 0)).then(|| extra.is_active());
            (g, deep)
        }
    };
    let (w, get2) = (w.clone(), get.clone());
    d.go(tr("save"), move || {
        let (g, deep) = get2();
        crate::work::set_modes(&w, p.clone(), g, deep, |_| {});
    });
    let save = d.buttons.last_child().unwrap();
    d.cancel();
    save.set_sensitive(false);
    let changed = move || save.set_sensitive(get() != Default::default());
    for c in &all {
        let f = changed.clone();
        c.connect_selected_notify(move |_| f());
    }
    extra.connect_toggled(move |_| changed());
    d.window.present();
}

const TRANSLATE: &str = "/blob/main/docs/translating.md";
const SPONSOR: &str = "https://github.com/sponsors/idanbarir";
/// Where donations in Bitcoin go. data/lightning.svg is the same address as a QR code.
const LIGHTNING: &str = "quickproof974@walletofsatoshi.com";
const SECTIONS: &[&str] = &["s_look", "s_files", "s_mouse", "s_menu", "s_own", "s_tags", "s_side", "s_apps", "s_guide", "s_keys", "s_about"];
/// Actions of the right-click menu that can be switched off.
pub const MENU: &[&str] = &["look", "run", "open_with", "open_tab", "open_side", "space", "terminal", "move_to", "copy_to", "extract", "compress", "lock_up", "vl_new", "tag", "pin", "copy_path", "delete_perm", "properties"];

/// The address for donations in Bitcoin, and its code to scan.
fn lightning(on: &gtk::Window) {
    let d = Dialog::new(on, tr("ab_bitcoin"), 380);
    d.body.append(&crate::icons::lightning(222, on.scale_factor()));
    let a = css(label(LIGHTNING), "bold");
    a.set_selectable(true);
    a.set_focusable(false);
    a.set_halign(gtk::Align::Center);
    d.body.append(&a);
    d.body.append(&css(wrap_label(tr("ab_bitcoin_note")), "dim"));
    let w = d.window.clone();
    d.go(tr("ab_bitcoin_copy"), move || w.clipboard().set_text(LIGHTNING));
    d.button(tr("close"), "", || {});
    d.window.present();
}

struct Set {
    w: Rc<Win>,
    window: gtk::Window,
    title: gtk::Label,
    nav: gtk::Box,
    body: gtk::Box,
    at: Cell<usize>,
    /// What the section scrolls in, and the section that is drawn there.
    view: gtk::Viewport,
    drawn: Cell<usize>,
}
/// Opens at a section, or at the first one.
pub fn settings(w: &Rc<Win>, at: &str) {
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
    let view = gtk::Viewport::new(None::<&gtk::Adjustment>, None::<&gtk::Adjustment>);
    view.set_child(Some(&body));
    s.set_child(Some(&view));
    s.set_hexpand(true);
    let all = hbox(0);
    all.append(&nav);
    all.append(&s);
    window.set_child(Some(&all));
    esc(&window);
    let s = Rc::new(Set { w: w.clone(), window, title, nav, body, at: Cell::new(SECTIONS.iter().position(|s| *s == at).unwrap_or(0)), view, drawn: Cell::new(0) });
    s.draw();
    s.window.present();
    gtk::prelude::GtkWindowExt::set_focus(&s.window, gtk::Widget::NONE);
}
impl Set {
    fn draw(self: &Rc<Self>) {
        self.window.set_direction(if i18n::rtl() { gtk::TextDirection::Rtl } else { gtk::TextDirection::Ltr });
        self.window.set_title(Some(tr("settings")));
        self.title.set_text(tr("settings"));
        let at = self.focused();
        // the page stays where it was while its parts are made anew
        self.view.set_scroll_to_focus(false);
        if self.drawn.replace(self.at.get()) != self.at.get() {
            if let Some(a) = self.view.vadjustment() {
                a.set_value(0.);
            }
        }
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
            "s_own" => self.own(),
            "s_tags" => self.tags(),
            "s_apps" => self.apps(),
            "s_guide" => self.guide(),
            "s_keys" => self.keys(),
            "s_about" => self.about(),
            _ => self.side(),
        }
        gtk::prelude::GtkWindowExt::set_focus(&self.window, gtk::Widget::NONE);
        if let Some(at) = at {
            self.refocus(&at);
        }
        self.view.set_scroll_to_focus(true);
    }
    /// Where the keyboard is: which child of which child, from the window down.
    fn focused(&self) -> Option<Vec<usize>> {
        let mut w = gtk::prelude::GtkWindowExt::focus(&self.window)?;
        let top = self.window.child()?;
        let mut at = vec![];
        while w != top {
            let up = w.parent()?;
            if w.is::<gtk::Popover>() {
                // an open list belongs to its button
                at.clear();
            } else {
                at.push(std::iter::successors(w.prev_sibling(), |x| x.prev_sibling()).count());
            }
            w = up;
        }
        at.reverse();
        Some(at)
    }
    /// Everything was made anew: the keyboard goes on from the same place, or
    /// from the nearest one if that is gone.
    fn refocus(&self, at: &[usize]) {
        let Some(mut w) = self.window.child() else { return };
        for n in at {
            let Some(c) = std::iter::successors(w.first_child(), |x| x.next_sibling()).take(n + 1).last() else { break };
            w = c;
        }
        if let Some(t) = w.downcast_ref::<gtk::Text>() {
            t.grab_focus_without_selecting();
        } else if !w.grab_focus() {
            w.child_focus(gtk::DirectionType::TabForward);
        }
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
    /// A scheme made from any colour.
    fn own_palette(self: &Rc<Self>, now: &str) {
        let c = gtk::ColorDialog::new();
        c.set_with_alpha(false);
        c.set_title(tr("own_color"));
        let b = css(gtk::ColorDialogButton::new(Some(c)), "ownsw");
        describe(&b, tr("own_color"));
        b.set_valign(gtk::Align::Center);
        match gtk::gdk::RGBA::parse(now).ok().filter(|_| now.starts_with('#')) {
            Some(c) => {
                b.set_rgba(&c);
                b.add_css_class("on");
            }
            None => b.set_rgba(&gtk::gdk::RGBA::new(0.48, 0.29, 0.79, 1.)),
        }
        let s = self.clone();
        b.connect_rgba_notify(move |b| {
            let c = b.rgba();
            let c = theme::hex([c.red(), c.green(), c.blue()].map(|v| v as f64));
            let s = s.clone();
            // this makes the page anew, with the button in it
            glib::idle_add_local_once(move || s.change(|x| x.palette = c));
        });
        let row = hbox(10);
        row.set_margin_top(10);
        row.append(&b);
        let v = vbox(0);
        v.append(&label(tr("own_color")));
        let n = css(wrap_label(tr("own_palette_note")), "dim small");
        n.set_width_chars(36);
        v.append(&n);
        row.append(&v);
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
        let langs: Vec<_> = i18n::langs().iter().enumerate().map(|(i, l)| (l.code.as_str(), i18n::in_lang(i, "lang_name"))).collect();
        self.seg("s_lang", c.lang.clone(), &langs, |c, v| c.lang = v.into());
        let r = css(hbox(8), "bt");
        r.set_margin_top(6);
        r.append(&self.web("github", "s_translate", TRANSLATE));
        self.body.append(&r);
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
        self.own_palette(&c.palette);
        self.seg("s_text", c.text.to_string(), &[("14", tr("s_small")), ("15", tr("s_normal")), ("17", tr("s_large"))], |c, v| c.text = v.parse().unwrap());
        self.app_icon(&c);
    }
    /// Klasor's own icon, as the desktop shows it.
    fn app_icon(self: &Rc<Self>, c: &config::Config) {
        self.heading(tr("s_appicon"));
        let row = hbox(4);
        let own = [&c.app_icon, &c.palette].into_iter().find(|c| c.starts_with('#')).cloned();
        let all = std::iter::once(String::new()).chain(theme::PALETTES.iter().map(|p| p.0.to_string())).chain(own).chain(["light".into(), "dark".into()]);
        for v in all {
            let tip = match v.as_str() {
                "" => tr("ai_first"),
                "light" => tr("ai_light"),
                "dark" => tr("ai_dark"),
                x if x.starts_with('#') => tr("own_color"),
                x => tr(&format!("p_{x}")),
            };
            let b = css(gtk::Button::new(), &format!("pickicon appicon ai-{}", if v == "light" || v == "dark" { v.as_str() } else { "any" }));
            b.set_child(Some(&crate::icons::logo_in(&v, 44, self.window.scale_factor())));
            b.set_tooltip_text(Some(tip));
            describe(&b, tip);
            if c.app_icon == v {
                b.add_css_class("on");
            }
            let s = self.clone();
            b.connect_clicked(move |_| match crate::desktop::icon(&v) {
                Ok(()) => s.change(|c| c.app_icon = v.clone()),
                Err(e) => s.w.toast(&trn("a_failed", e)),
            });
            row.append(&b);
        }
        self.body.append(&row);
        self.body.append(&css(wrap_label(tr("s_appicon_note")), "dim small"));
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
        self.drop(tr("s_defview"), &c.default_view, ["details", "list", "icons", "columns"].map(|k| (k.into(), tr(k).into())).into(), |c, v| {
            c.default_view = v.into();
            // forget nothing the user set for a folder; only the shared view follows
            if let Some(x) = c.views.get_mut("*") {
                x.view = v.into();
            }
        });
        self.drop(tr("s_archives"), &c.archives, [("extract", "s_ar_extract"), ("unpack", "s_ar_unpack"), ("look", "s_ar_look"), ("app", "s_ar_app")].map(|(k, t)| (k.into(), tr(t).into())).into(), |c, v| c.archives = v.into());
        self.drop(tr("s_vault_idle"), &c.vault_idle, [("10m", "vi_10"), ("30m", "vi_30"), ("2h", "vi_120"), ("0", "vi_never")].map(|(k, t)| (k.into(), tr(t).into())).into(), |c, v| c.vault_idle = v.into());
        self.sw(tr("s_near"), c.search_near, |c, v| c.search_near = v);
        self.sw(tr("s_check"), c.check_moves, |c, v| c.check_moves = v);
        self.sw(tr("s_tabs"), c.keep_tabs, |c, v| {
            c.keep_tabs = v;
            if !v {
                c.tabs.clear();
                c.beside.clear();
            }
        });
        self.sw(tr("s_perfolder"), c.per_folder, |c, v| c.per_folder = v);
        self.sw(tr("s_dirfirst"), c.dirs_first, |c, v| c.dirs_first = v);
        self.sw(tr("s_ext"), c.ext, |c, v| c.ext = v);
        self.sw(tr("s_hidden"), c.hidden, |c, v| c.hidden = v);
        self.sw(tr("s_info"), c.info, |c, v| c.info = v);
        self.heading(tr("look"));
        self.sw(tr("s_look_play"), c.look_play, |c, v| c.look_play = v);
        self.sw(tr("s_look_facts"), c.look_facts, |c, v| c.look_facts = v);
        self.heading(tr("s_cols"));
        self.sw(tr("s_times"), c.times, |c, v| c.times = v);
        for k in config::COLUMNS.iter().copied().filter(|k| *k != "name") {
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
        let n = label(&trn("ab_version", crate::version()));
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
        for (icon, t, path) in [("github", "ab_site", ""), ("", "ab_news", "/releases"), ("", "ab_report", "/issues")] {
            r.append(&self.web(icon, t, path));
        }
        self.body.append(&r);
        let r = css(hbox(8), "bt");
        r.set_margin_top(8);
        r.append(&self.web("github", "s_translate", TRANSLATE));
        self.body.append(&r);
        let l = css(wrap_label(tr("ab_support_note")), "dim");
        l.set_margin_top(14);
        self.body.append(&l);
        let r = css(hbox(8), "bt");
        r.set_margin_top(6);
        r.append(&self.web("heart", "ab_support", SPONSOR));
        let on = self.window.clone();
        r.append(&button("bolt", Some(tr("ab_bitcoin")), "", move || lightning(&on)));
        self.body.append(&r);
        let on = config::get(|c| c.news);
        let gap = vbox(0);
        gap.set_margin_top(14);
        self.body.append(&gap);
        self.sw(tr("nw_on"), on, |c, v| c.news = v);
        self.body.append(&css(wrap_label(tr("nw_on_note")), "dim small"));
        let r = css(hbox(10), "bt");
        r.set_margin_top(8);
        let said = css(wrap_label(""), "dim");
        let (l, w) = (said.clone(), self.w.clone());
        let b = button("", Some(tr("nw_check")), "", || {});
        b.connect_clicked(move |b| {
            b.set_sensitive(false);
            l.set_text(tr("nw_busy"));
            let (l, w, b) = (l.clone(), w.clone(), b.clone());
            glib::spawn_future_local(async move {
                let ok = crate::news::check().await;
                b.set_sensitive(true);
                w.news_changed();
                l.set_text(&match crate::news::latest() {
                    _ if !ok => tr("nw_fail").into(),
                    Some(v) => trn("nw_out", v),
                    None => tr("nw_none").into(),
                });
            });
        });
        r.append(&b);
        r.append(&said);
        self.body.append(&r);
    }
    /// A button to a page of Klasor's on GitHub, or to a whole address.
    fn web(&self, icon: &str, t: &str, path: &'static str) -> gtk::Button {
        let w = self.window.clone();
        button(icon, Some(tr(t)), "", move || {
            let to = if path.starts_with("https:") { path.into() } else { format!("{}{path}", env!("CARGO_PKG_REPOSITORY")) };
            gtk::UriLauncher::new(&to).launch(Some(&w), gio::Cancellable::NONE, |_| ());
        })
    }
    /// A short chapter on every part of Klasor, and the tour.
    fn guide(self: &Rc<Self>) {
        self.body.append(&css(wrap_label(tr("gd_what")), "dim"));
        let r = css(hbox(8), "bt");
        r.set_margin_top(10);
        r.set_margin_bottom(14);
        let s = self.clone();
        r.append(&css(button("", Some(tr("gd_tour")), "", move || {
            s.window.close();
            crate::tour::start(&s.w);
        }), "go"));
        self.body.append(&r);
        for (head, text) in i18n::guide() {
            let x = css(gtk::Expander::new(None), "chapter");
            x.set_label_widget(Some(&css(label(head), "bold")));
            let v = vbox(8);
            x.set_margin_bottom(9);
            v.set_margin_top(6);
            v.set_margin_bottom(6);
            v.set_margin_start(18);
            for t in text {
                v.append(&wrap_label(&t));
            }
            x.set_child(Some(&v));
            self.body.append(&x);
        }
    }
    fn keys(self: &Rc<Self>) {
        for (head, keys) in crate::keys::SHORTCUTS {
            self.heading(tr(head));
            let g = gtk::Grid::new();
            g.set_row_spacing(6);
            g.set_column_spacing(16);
            for (i, (k, what)) in keys.iter().enumerate() {
                // each way to do it stands by itself
                let h = hbox(6);
                h.set_size_request(210, -1);
                h.set_valign(gtk::Align::Start);
                for one in k.split("  ") {
                    // back is where reading came from
                    let one = match one {
                        "Alt+BACK" => if i18n::rtl() { "Alt+→" } else { "Alt+←" },
                        "Alt+ON" => if i18n::rtl() { "Alt+←" } else { "Alt+→" },
                        k if k.starts_with("k:") => tr(&k[2..]),
                        k => k,
                    };
                    h.append(&css(label(&format::isolate(one)), "key small"));
                }
                g.attach(&h, 0, i as i32, 1, 1);
                let l = wrap_label(tr(what));
                l.set_hexpand(true);
                g.attach(&l, 1, i as i32, 1, 1);
            }
            self.body.append(&g);
        }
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
    fn own(self: &Rc<Self>) {
        let what = wrap_label(tr("ow_what"));
        what.set_margin_bottom(10);
        self.body.append(&what);
        let all = config::get(|c| c.own.clone());
        let n = all.len();
        for (i, o) in all.into_iter().enumerate() {
            let h = css(hbox(6), "setrow");
            let ic = crate::icons::Glyph::new(&o.icon);
            ic.set_margin_end(6);
            h.append(&ic);
            let v = vbox(1);
            v.set_hexpand(true);
            v.append(&name_label(&o.name));
            let cmd = css(name_label(&format::ltr(&o.run)), "dim small");
            cmd.set_ellipsize(pango::EllipsizeMode::End);
            cmd.set_max_width_chars(46);
            cmd.set_halign(gtk::Align::Start);
            v.append(&cmd);
            h.append(&v);
            for (icon, tip, by) in [("up", "ow_up", -1), ("down", "ow_down", 1)] {
                let s = self.clone();
                let b = button(icon, None, tr(tip), move || s.change(|c| crate::own::shift(&mut c.own, i, by)));
                b.set_sensitive(if by < 0 { i > 0 } else { i + 1 < n });
                h.append(&b);
            }
            let (s, o2) = (self.clone(), o.clone());
            h.append(&button("ren", None, tr("ow_edit"), move || {
                let s2 = s.clone();
                crate::own::edit(&s.window, Some(i), o2.clone(), move || s2.later())
            }));
            let (s, name) = (self.clone(), format::isolate(&o.name));
            h.append(&button("trash", None, tr("ow_remove"), move || {
                let d = Dialog::ask(&s.window, tr("ow_remove"), &trn("ow_remove_note", &name));
                let s = s.clone();
                d.go(tr("cancel"), || {});
                d.button(tr("ow_remove"), "bad", move || s.change(|c| if i < c.own.len() { c.own.remove(i); }));
                d.window.present();
            }));
            let w = gtk::Switch::new();
            w.set_active(!o.off);
            w.set_valign(gtk::Align::Center);
            w.set_margin_start(6);
            describe(&w, &o.name);
            w.connect_active_notify(move |w| config::set(|c| if let Some(o) = c.own.get_mut(i) { o.off = !w.is_active() }));
            h.append(&w);
            self.body.append(&h);
        }
        let h = css(hbox(0), "bt");
        h.set_margin_top(16);
        let (s, h2) = (self.clone(), h.downgrade());
        h.append(&button("plus", Some(tr("ow_add")), "", move || if let Some(b) = h2.upgrade().and_then(|h| h.first_child()) {
            let s2 = s.clone();
            crate::own::add_menu(&b, &s.window, move || s2.later());
        }));
        self.body.append(&h);
    }
    fn tags(self: &Rc<Self>) {
        let what = wrap_label(tr("tg_what"));
        what.set_margin_bottom(10);
        self.body.append(&what);
        let all = config::get(|c| c.tags.clone());
        let (n, known) = (all.len(), crate::tags::known());
        if n > 0 {
            let l = css(label(tr("tg_in_side")), "dim small");
            l.set_halign(gtk::Align::End);
            self.body.append(&l);
        }
        for (i, t) in all.into_iter().enumerate() {
            let h = css(hbox(6), "setrow");
            let m = crate::tagging::mark(&t, 20);
            m.set_margin_end(6);
            h.append(&m);
            let v = vbox(1);
            v.set_hexpand(true);
            v.append(&name_label(&t.label()));
            v.append(&css(name_label(&i18n::count("item1", "items", known.files(std::slice::from_ref(&t.name), None).len())), "dim small"));
            h.append(&v);
            for (icon, tip, by) in [("up", "ow_up", -1), ("down", "ow_down", 1)] {
                let s = self.clone();
                let b = button(icon, None, tr(tip), move || s.change(|c| crate::own::shift(&mut c.tags, i, by)));
                b.set_sensitive(if by < 0 { i > 0 } else { i + 1 < n });
                h.append(&b);
            }
            let (s, t2) = (self.clone(), t.clone());
            h.append(&button("ren", None, tr("tg_edit"), move || {
                let s2 = s.clone();
                crate::tagging::edit(&s.w, &s.window, Some(t2.clone()), move || s2.later())
            }));
            let (s, t2) = (self.clone(), t.clone());
            h.append(&button("trash", None, tr("tg_remove"), move || {
                let s2 = s.clone();
                crate::tagging::remove(&s.w, &s.window, &t2, move || s2.later())
            }));
            let w = gtk::Switch::new();
            w.set_active(!t.off);
            w.set_valign(gtk::Align::Center);
            w.set_margin_start(6);
            describe(&w, &t.label());
            w.set_tooltip_text(Some(tr("tg_in_side")));
            let s = self.clone();
            w.connect_active_notify(move |w| {
                config::set(|c| if let Some(t) = c.tags.get_mut(i) { t.off = !w.is_active() });
                s.w.side_changed();
            });
            h.append(&w);
            self.body.append(&h);
        }
        let h = css(hbox(0), "bt");
        h.set_margin_top(16);
        h.set_margin_bottom(16);
        let (s, h2) = (self.clone(), h.downgrade());
        h.append(&button("plus", Some(tr("tg_add")), "", move || if let Some(b) = h2.upgrade().and_then(|h| h.first_child()) {
            let s2 = s.clone();
            crate::tagging::add_menu(&s.w, &b, &s.window, move || s2.later());
        }));
        self.body.append(&h);
        let c = config::get(|c| c.clone());
        self.sw(tr("tg_marks"), c.tag_marks, |c, v| c.tag_marks = v);
        self.sw(tr("tg_side"), config::has_place(&c.side, "tags"), |c, v| config::show_place(&mut c.side, "tags", v));
    }
    fn side(self: &Rc<Self>) {
        self.heading(tr("s_places"));
        let side = config::get(|c| c.side.clone());
        for id in config::default_side().into_iter().filter_map(|s| s.id) {
            // not what this computer does not have
            if !matches!(id.as_str(), "mounts" | "tags" | "vaults") && system::special(&id).is_none() {
                continue;
            }
            let own = side.iter().find(|s| s.id.as_deref() == Some(&id)).and_then(|s| s.label.clone());
            let k = id.clone();
            self.sw(&own.unwrap_or_else(|| tr(&id).into()), config::has_place(&side, &id), move |c, v| config::show_place(&mut c.side, &k, v));
        }
        self.sw(tr("s_server"), config::get(|c| c.server_button), |c, v| c.server_button = v);
        self.heading(tr("s_order"));
        self.body.append(&wrap_label(tr("s_sidehelp")));
        let s = self.clone();
        let b = button("", Some(tr("s_sidereset")), "", move || s.change(|c| c.side = config::default_side()));
        let h = css(hbox(0), "bt");
        h.set_margin_top(16);
        h.append(&b);
        self.body.append(&h);
    }
}
