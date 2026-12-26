//! The sidebar: one list in which headings, built-in places and personal
//! folders can sit in any order.

use crate::config::{self, list_end, move_entry, move_list, Side};
use crate::dialogs;
use crate::i18n::tr;
use crate::icons::{self, Glyph};
use crate::{server, system, tagging, tags, theme, vault};
use crate::ui::*;
use crate::window::Win;
use crate::work;
use gtk::prelude::*;
use gtk::{gdk, glib};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub fn label_of(s: &Side) -> String {
    if let Some(h) = &s.heading {
        return if matches!(h.as_str(), "my" | "places" | "drives" | "tags") { tr(h).into() } else { h.clone() };
    }
    s.label.clone().unwrap_or_else(|| system::side_path(s).map(|p| system::title(&p)).unwrap_or_default())
}
/// Colour class for entry `k`: its own, or the one of its list.
fn hue(side: &[Side], k: usize) -> Option<String> {
    let s = &side[k];
    if s.heading.is_some() {
        return s.color.clone().filter(|_| !s.plain_heading);
    }
    s.color.clone().or_else(|| {
        let h = side[..k].iter().rev().find(|s| s.heading.is_some())?;
        h.color.clone().filter(|_| !h.plain_icons)
    })
}

/// How the sidebar shows a folder: its own icon, if it has one, and colour.
pub fn look_of(p: &Path) -> Option<(Option<String>, Option<String>)> {
    if let Some(t) = tags::of_page(p) {
        return tags::get(t).map(|t| (Some(t.icon.unwrap_or("glyph:dot".into())), t.color));
    }
    config::get(|c| {
        let all = || (0..c.side.len()).filter(|k| c.side[*k].heading.is_none() && system::side_path(&c.side[*k]).as_deref() == Some(p));
        // of two entries for one folder, the one with an icon speaks for it
        let k = all().find(|k| c.side[*k].icon.is_some()).or_else(|| all().next())?;
        Some((c.side[k].icon.clone(), hue(&c.side, k)))
    })
}

fn row(w: &Rc<Win>, icon: &str, own: Option<&str>, text: &str, path: PathBuf, hue: Option<String>, here: &Path) -> gtk::Box {
    let (a, p) = (w.clone(), path.clone());
    let b = line(icon, own, text, hue, move || a.go(&p));
    if path == here {
        b.add_css_class("on");
    }
    if system::place_of(&path).is_none() && !system::is_list(&path) {
        b.set_tooltip_text(Some(&system::shown(&path)));
    }
    let w = w.clone();
    on_click(&b, 2, move |_, _, _, _| w.new_tab(path.clone(), false));
    b
}
/// The look of an entry, and what it does when pressed.
fn line(icon: &str, own: Option<&str>, text: &str, hue: Option<String>, go: impl Fn() + Clone + 'static) -> gtk::Box {
    let b = css(hbox(10), "siderow");
    let g = own.and_then(|i| icons::chosen(i, 20)).unwrap_or_else(|| Glyph::new(icon).upcast());
    if let Some(h) = hue {
        g.add_css_class(&theme::hue(&h));
    }
    b.append(&g);
    let l = name_label(text);
    l.set_hexpand(true);
    b.append(&l);
    b.set_focusable(true);
    b.set_accessible_role(gtk::AccessibleRole::Link);
    describe(&b, text);
    let g = gtk::GestureClick::new();
    let go2 = go.clone();
    g.connect_released(move |g, _, x, y| {
        if g.widget().is_some_and(|w| w.contains(x, y)) {
            go2()
        }
    });
    b.add_controller(g);
    let k = gtk::EventControllerKey::new();
    k.connect_key_pressed(move |_, key, _, _| {
        if matches!(key, gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::space) {
            go();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    b.add_controller(k);
    b
}
/// A connected drive or server, or one that a click connects.
fn spot(w: &Rc<Win>, s: server::Spot, hue: Option<String>, here: &Path) -> gtk::Box {
    let s = Rc::new(s);
    let r = match &s.path {
        Some(p) => row(w, s.icon, None, &s.name, p.clone(), hue, here),
        None => {
            let (w, s2) = (w.clone(), s.clone());
            let r = css(line(s.icon, None, &s.name, hue, move || server::enter(&w, &s2.path, &s2.saved, &s2.volume)), "away");
            r.set_tooltip_text(Some(tr(if s.saved.is_some() { "sv_away" } else { "sv_unopened" })));
            r
        }
    };
    if let Some(m) = s.mount.clone().filter(|_| w.pick.is_none()) {
        let (w, n) = (w.clone(), s.name.clone());
        let b = button("", None, tr(if m.icon == "net" { "ej_server_do" } else { "ej_do" }), move || server::eject(&w, &m, &n));
        b.set_child(Some(&Glyph::sized("l/eject", 15)));
        b.set_valign(gtk::Align::Center);
        r.append(&b);
    }
    let w = w.clone();
    on_click(&r, 3, move |g, _, x, y| {
        let at = |f: fn(&Rc<Win>, &Path)| {
            let (w, s) = (w.clone(), s.clone());
            move || f(&w, s.path.as_deref().unwrap())
        };
        let on = |f: fn(&Rc<Win>, &server::Spot)| {
            let (w, s) = (w.clone(), s.clone());
            move || f(&w, &s)
        };
        let mut v = vec![item("folder", tr(if s.path.is_some() { "open" } else { "sv_connect" }), "", on(|w, s| server::enter(w, &s.path, &s.saved, &s.volume)))];
        if s.path.is_some() {
            v.push(item("plus", tr("open_tab"), "", at(|w, p| w.new_tab(p.into(), true))));
            v.push(item("term", tr("terminal"), "", at(|w, p| w.terminal(p))));
            v.push(item("space", tr("space"), "", at(crate::space::open)));
        }
        if s.saved.is_some() {
            v.push(Row::Sep);
            v.push(item("ren", tr("rename_side"), "", on(|w, s| server::rename(w, s.saved.as_ref().unwrap()))));
            v.push(item("x", tr("remove_side"), "", on(|w, s| server::forget(w, s.saved.as_ref().unwrap()))));
        }
        if let Some(m) = s.mount.as_ref().filter(|_| w.pick.is_none()) {
            v.push(Row::Sep);
            v.push(item("l/eject", tr(if m.icon == "net" { "ej_server_do" } else { "ej_do" }), "", on(|w, s| server::eject(w, s.mount.as_ref().unwrap(), &s.name))));
        }
        let dev = if s.icon == "net" || w.pick.is_some() { None } else { crate::drive::device(s.path.as_deref(), s.volume.as_ref()) };
        if let Some(dev) = dev {
            v.push(Row::Sep);
            let (w, n) = (w.clone(), s.name.clone());
            v.push(item("l/eraser", tr("fm_do"), "", move || crate::drive::ask(&w, dev.clone(), n.clone())));
        }
        menu(&g.widget().unwrap(), x, y, v);
    });
    r
}

/// A vault: a click opens it, the lock beside an open one closes it.
fn safe(w: &Rc<Win>, src: PathBuf, at: Option<PathBuf>, hue: Option<String>, here: &Path) -> gtk::Box {
    let name = vault::name(&src);
    let (a, s) = (w.clone(), src.clone());
    let r = line(if at.is_some() { "l/lock-open" } else { "l/lock" }, None, &name, hue, move || a.go(&s));
    r.set_tooltip_text(Some(&format!("{}\n{}", tr(if at.is_some() { "vl_is_open" } else { "vl_is_locked" }), system::shown(&src))));
    match &at {
        Some(p) => {
            if here == p {
                r.add_css_class("on");
            }
            let (w, p) = (w.clone(), p.clone());
            let b = button("", None, tr("vl_lock"), move || vault::lock(&w, &p, |_| {}));
            b.set_child(Some(&Glyph::sized("l/lock", 15)));
            b.set_valign(gtk::Align::Center);
            r.append(&b);
        }
        None => r.add_css_class("away"),
    }
    let w = w.clone();
    on_click(&r, 3, move |g, _, x, y| {
        let on = |f: fn(&Rc<Win>, &Path)| {
            let (w, p) = (w.clone(), src.clone());
            move || f(&w, &p)
        };
        let mut v = vec![item("folder", tr("open"), "", on(|w, p| w.go(p)))];
        if w.pick.is_none() {
            v.push(item("plus", tr("open_tab"), "", on(|w, p| w.new_tab(p.into(), true))));
        }
        if let Some(at) = &at {
            let (a, p) = (w.clone(), at.clone());
            v.push(item("l/lock", tr("vl_lock"), "", move || vault::lock(&a, &p, |_| {})));
            if let Some(t) = crate::ops::Ops::user().trash_in(at).filter(|_| w.pick.is_none()) {
                let a = w.clone();
                v.push(item("trash", tr("vl_trash"), "", move || a.go(&t)));
            }
        }
        v.push(Row::Sep);
        if w.pick.is_none() {
            v.push(item("search", tr("vl_where"), "", on(|w, p| w.go_to_file(p))));
            v.push(item("l/key-round", tr("vl_change"), "", on(vault::change)));
            v.push(item("l/lightbulb", tr("vl_hint_menu"), "", on(vault::change_hint)));
        }
        if at.is_none() {
            v.push(item("x", tr("remove_side"), "", on(|w, p| {
                config::set(|c| c.vaults.retain(|x| x != p));
                w.side_changed();
                w.toast(tr("vl_forgotten"));
            })));
        }
        menu(&g.widget().unwrap(), x, y, v);
    });
    r
}

pub fn fill(w: &Rc<Win>) {
    let ui = w.ui();
    let b = &ui.side;
    // keep the scroll position across a rebuild
    let adj = ui.side_scroll.vadjustment();
    let pos = adj.value();
    clear(b);
    let side = config::get(|c| c.side.clone());
    let here = w.dir();
    // where only a folder can be the answer, a list of files is no help
    let dirs = w.pick.as_ref().is_some_and(|p| !p.wants_files());
    for (k, s) in side.iter().enumerate() {
        if s.off || dirs && (matches!(s.id.as_deref(), Some("recent" | "tags")) || s.heading.as_deref() == Some("tags")) {
            // the lines here and those in the settings go by the same numbers
            b.append(&vbox(0));
            continue;
        }
        let text = label_of(s);
        let c = if s.heading.is_some() {
            let h = css(hbox(6), "sidehead small");
            if let Some(i) = s.icon.as_deref().and_then(|i| icons::chosen(i, 18)) {
                if let Some(c) = hue(&side, k) {
                    i.add_css_class(&theme::hue(&c));
                }
                h.append(&i);
            }
            let l = name_label(&text);
            l.set_hexpand(true);
            if let Some(c) = hue(&side, k) {
                l.add_css_class(&theme::hue(&c));
            }
            h.append(&l);
            let win = w.clone();
            let mine = s.heading.as_deref() == Some("tags");
            let plus = button("", None, tr(if mine { "tg_new" } else { "add_folder" }), move || if mine { tagging::edit(&win, win.window.upcast_ref(), None, || {}) } else { dialogs::add_folder(&win, k) });
            plus.set_child(Some(&Glyph::sized("plus", 15)));
            h.append(&plus);
            let win = w.clone();
            on_click(&h, 1, move |_, n, _, _| {
                if n == 2 {
                    dialogs::rename_side(&win, k)
                }
            });
            h
        } else if s.id.as_deref() == Some("mounts") {
            // an invisible place holder that shows whatever is connected
            let m = vbox(0);
            for x in server::spots() {
                m.append(&spot(w, x, hue(&side, k), &here));
            }
            m
        } else if s.id.as_deref() == Some("vaults") {
            let v = vbox(0);
            for (src, at) in vault::all() {
                v.append(&safe(w, src, at, hue(&side, k), &here));
            }
            v
        } else if s.id.as_deref() == Some("tags") {
            let v = vbox(0);
            for t in tagging::in_side() {
                let r = row(w, "l/tag", Some(t.icon.as_deref().unwrap_or("glyph:dot")), &t.label(), tags::page(&t.name), t.color.clone().or_else(|| hue(&side, k)), &here);
                let w = w.clone();
                on_click(&r, 3, move |g, _, x, y| tagging::context(&w, &t, &g.widget().unwrap(), x, y));
                v.append(&r);
            }
            v
        } else {
            let Some(p) = system::side_path(s) else {
                // a place this computer does not have: keep its line in the settings, show nothing
                b.append(&vbox(0));
                continue;
            };
            let r = row(w, system::icon_of(&p), s.icon.as_deref(), &text, p.clone(), hue(&side, k), &here);
            if s.id.as_deref() == Some("disk") {
                let v = vbox(0);
                v.append(&r);
                let bar = gtk::ProgressBar::new();
                v.append(&bar);
                let bar = bar.downgrade();
                glib::spawn_future_local(async move {
                    if let (Some((free, all)), Some(b)) = (crate::window::space(glib::home_dir()).await, bar.upgrade()) {
                        b.set_fraction(1. - free as f64 / all.max(1) as f64);
                    }
                });
                v
            } else {
                r
            }
        };
        if !matches!(s.id.as_deref(), Some("mounts" | "vaults" | "tags")) {
            let (win, s) = (w.clone(), s.clone());
            on_click(&c, 3, move |g, _, x, y| context(&win, &s, k, &g.widget().unwrap(), x, y));
        }
        let d = gtk::DragSource::new();
        d.set_actions(gdk::DragAction::MOVE);
        d.connect_prepare(move |d, x, y| {
            let c = d.widget()?;
            d.set_icon(Some(&gtk::WidgetPaintable::new(Some(&c))), x as i32, y as i32);
            Some(gdk::ContentProvider::for_value(&format!("klasor-side:{k}").to_value()))
        });
        c.add_controller(d);
        b.append(&c);
    }
    glib::idle_add_local_once(move || adj.set_value(pos));
}

fn context(w: &Rc<Win>, was: &Side, k: usize, at: &gtk::Widget, x: f64, y: f64) {
    let side = config::get(|c| c.side.clone());
    // changed elsewhere: what would be done here would be done to another place
    let Some(s) = side.get(k).filter(|s| *s == was) else { return fill(w) };
    let mut r = vec![];
    let head = s.heading.is_some();
    if let Some(p) = system::side_path(s) {
        let (a, b, c, p2, p3) = (w.clone(), w.clone(), w.clone(), p.clone(), p.clone());
        r.push(item("folder", tr("open"), "", move || a.go(&p)));
        r.push(item("plus", tr("open_tab"), "", move || b.new_tab(p2.clone(), true)));
        let recent = s.id.as_deref() == Some("recent");
        if !recent {
            r.push(item("term", tr("terminal"), "", move || c.terminal(&p3)));
        } else if w.pick.is_none() {
            r.push(item("l/eraser", tr("re_clear"), "", move || work::clear_recent(&c)));
        }
        if !recent && s.id.as_deref() != Some("trash") {
            let (w, p) = (w.clone(), system::side_path(s).unwrap());
            r.push(item("space", tr("space"), "", move || crate::space::open(&w, &p)));
        }
        r.push(Row::Sep);
    }
    let change = |f: fn(&mut Vec<Side>, usize)| {
        let w = w.clone();
        move || {
            config::set(|c| f(&mut c.side, k));
            w.side_changed()
        }
    };
    let (a, b, c, i) = (w.clone(), w.clone(), w.clone(), w.clone());
    r.push(item("ren", tr(if head { "rename_list" } else { "rename_side" }), "", move || dialogs::rename_side(&a, k)));
    r.push(item("drop", tr("color_menu"), "", move || dialogs::color(&b, k)));
    r.push(item("star", tr("icon_menu"), "", move || dialogs::icon(&i, k)));
    r.push(item_if(k > 0, "up", tr("move_up"), "", change(|s, k| {
        if s[k].heading.is_some() {
            let to = (0..k).rev().find(|i| s[*i].heading.is_some()).unwrap_or(0);
            move_list(s, k, to)
        } else {
            let to = (0..k).rev().find(|i| !s[*i].off).unwrap_or(0);
            move_entry(s, k, to)
        }
    })));
    let last = if head { list_end(&side, k) == side.len() } else { k + 1 == side.len() };
    r.push(item_if(!last, "down", tr("move_down"), "", change(|s, k| {
        if s[k].heading.is_some() {
            let to = list_end(s, list_end(s, k));
            move_list(s, k, to)
        } else {
            let to = (k + 1..s.len()).find(|i| !s[*i].off).unwrap_or(s.len() - 1);
            move_entry(s, k, to + 1)
        }
    })));
    r.push(item("head", tr("new_list_above"), "", move || dialogs::new_list(&c, k)));
    r.push(Row::Sep);
    if s.id.is_some() {
        // built in, so it is only switched off
        let (a, id) = (w.clone(), s.id.clone().unwrap());
        r.push(item("x", tr("hide_side"), "", move || {
            config::set(|c| config::show_place(&mut c.side, &id, false));
            a.side_changed();
            a.toast(tr("hidden_side"));
        }));
    } else {
        r.push(item("x", tr(if head { "remove_heading" } else { "remove_side" }), "", change(|s, k| { s.remove(k); })));
    }
    if w.pick.is_none() {
        let a = w.clone();
        r.push(item("set", tr("choose_side"), "", move || dialogs::settings(&a, "s_side")));
    }
    menu(at, x, y, r);
}

pub fn pin(w: &Rc<Win>, p: &Path) {
    // the sidebar would tell its name, and it is there only while the vault is open
    if vault::inside(p) {
        return w.toast(tr("vl_no_pin"));
    }
    config::set(|c| {
        let at = if c.side.first().is_some_and(|s| s.heading.is_some()) { list_end(&c.side, 0) } else { 0 };
        c.side.insert(at, Side::folder(p.into()));
    });
    w.side_changed();
    w.toast(tr("pinned"));
}

/// Accepts folders from the file list and the sidebar's own entries.
/// Called once for every newly built sidebar.
pub fn accept_drops(w: &Rc<Win>) {
    if w.pick.is_some() {
        return;
    }
    let ui = w.ui();
    let t = gtk::DropTarget::new(glib::Type::INVALID, gdk::DragAction::COPY | gdk::DragAction::MOVE);
    t.set_types(&[gdk::FileList::static_type(), String::static_type()]);
    t.set_preload(true);
    let slot: Rc<Cell<Option<usize>>> = Rc::default();
    // the folder under the pointer, when files would go into it
    let into: Rc<RefCell<Option<PathBuf>>> = Rc::default();
    let speed: Rc<Cell<f64>> = Rc::default();
    let marked: Rc<RefCell<Option<gtk::Widget>>> = Rc::default();
    let unmark = {
        let m = marked.clone();
        move || {
            if let Some(w) = m.take() {
                w.remove_css_class("ins");
                w.remove_css_class("insa");
                w.remove_css_class("over");
            }
        }
    };
    // scrolls by itself while a drag rests near the top or the bottom
    let (sc, sp) = (ui.side_scroll.clone(), speed.clone());
    ui.side_scroll.add_tick_callback(move |_, _| {
        if sp.get() != 0. {
            let a = sc.vadjustment();
            a.set_value(a.value() + sp.get());
        }
        glib::ControlFlow::Continue
    });
    let (sc, b, sl, sp, un, mk, inn) = (ui.side_scroll.clone(), ui.side.clone(), slot.clone(), speed.clone(), unmark.clone(), marked.clone(), into.clone());
    t.connect_motion(move |t, _, y| {
        let h = sc.height() as f64;
        sp.set(if y < 45. { -7. } else if y > h - 45. { 7. } else { 0. });
        un();
        let from = t.value().and_then(|v| v.get::<String>().ok()).and_then(|s| s.strip_prefix("klasor-side:")?.parse::<usize>().ok());
        let side = config::get(|c| c.side.clone());
        if !t.value().is_some_and(|v| v.is::<gdk::FileList>()) && from.is_none() && t.value().is_some() {
            sl.set(None);
            return gdk::DragAction::empty();
        }
        let kids: Vec<gtk::Widget> = std::iter::successors(b.first_child(), |c| c.next_sibling()).collect();
        let span = |c: &gtk::Widget| c.compute_bounds(&sc).map_or((0., 0.), |r| (r.y() as f64, (r.y() + r.height()) as f64));
        inn.take();
        if from.is_none() {
            let src = work::dragged(t);
            let pins = !src.is_empty() && src.iter().all(|p| p.is_dir());
            let hit = kids.iter().enumerate().find_map(|(i, c)| {
                // connected drives sit together in one line of the list
                if side.get(i)?.off || side[i].id.as_deref() == Some("recent") {
                    return None;
                }
                let inner: Vec<gtk::Widget> = if matches!(side.get(i)?.id.as_deref(), Some("mounts" | "vaults" | "tags")) { std::iter::successors(c.first_child(), |c| c.next_sibling()).collect() } else { vec![c.clone()] };
                let mounts = if inner.len() == 1 && inner[0] == *c { vec![] } else if side[i].id.as_deref() == Some("vaults") { vault::all().into_iter().map(|(src, at)| at.unwrap_or(src)).collect() } else if side[i].id.as_deref() == Some("tags") { tagging::in_side().iter().map(|t| tags::page(&t.name)).collect() } else { system::mounts().into_iter().map(|m| m.path).collect() };
                inner.into_iter().enumerate().find_map(|(n, c)| {
                    let (a, z) = span(&c);
                    let f = (y - a) / (z - a).max(1.);
                    let edge = if pins && side[i].id.as_deref() != Some("tags") { 0.28 } else { 0. };
                    let p = if mounts.is_empty() { system::side_path(&side[i]) } else { mounts.get(n).cloned() };
                    (f >= edge && f < 1. - edge).then_some((c, p?))
                })
            });
            if let Some((c, p)) = hit {
                sl.set(None);
                if !work::fits(&src, &p) {
                    return gdk::DragAction::empty();
                }
                c.add_css_class("over");
                mk.replace(Some(c));
                let copy = work::drop_copies(t, &src, &p);
                inn.replace(Some(p));
                return if copy { gdk::DragAction::COPY } else { gdk::DragAction::MOVE };
            }
            if !pins {
                sl.set(None);
                return gdk::DragAction::empty();
            }
        }
        let at = match from.filter(|k| side.get(*k).is_some_and(|s| s.heading.is_some())) {
            // a whole list goes before or after another list, never inside it
            Some(_) => {
                let mut heads: Vec<usize> = (0..side.len()).filter(|i| side[*i].heading.is_some()).collect();
                if heads.first() != Some(&0) {
                    heads.insert(0, 0);
                }
                heads.into_iter().find_map(|a| {
                    let z = list_end(&side, a);
                    let (top, end) = (span(kids.get(a)?).0, span(kids.get(z - 1)?).1);
                    (y < end || z == side.len()).then(|| if y < (top + end) / 2. { a } else { z })
                })
            }
            None => Some(kids.iter().position(|c| { let s = span(c); y < (s.0 + s.1) / 2. }).unwrap_or(side.len())),
        };
        sl.set(at);
        if let Some(at) = at {
            let (w, c) = if at < kids.len() { (kids.get(at), "ins") } else { (kids.last(), "insa") };
            if let Some(w) = w {
                w.add_css_class(c);
                mk.replace(Some(w.clone()));
            }
        }
        if from.is_some() { gdk::DragAction::MOVE } else { gdk::DragAction::COPY }
    });
    let (un, sp) = (unmark.clone(), speed.clone());
    t.connect_leave(move |_| {
        un();
        sp.set(0.);
    });
    let win = w.clone();
    t.connect_drop(move |t, v, _, _| {
        unmark();
        speed.set(0.);
        if let (Some(p), Ok(l)) = (into.take(), v.get::<gdk::FileList>()) {
            let src: Vec<PathBuf> = l.files().into_iter().filter_map(|f| f.path()).collect();
            let copy = work::drop_copies(t, &src, &p);
            let win = win.clone();
            glib::idle_add_local_once(move || work::transfer(&win, src, p, copy));
            return true;
        }
        let Some(at) = slot.take() else { return false };
        if let Ok(s) = v.get::<String>() {
            let Some(k) = s.strip_prefix("klasor-side:").and_then(|k| k.parse::<usize>().ok()) else { return false };
            config::set(|c| {
                if k < c.side.len() {
                    if c.side[k].heading.is_some() { move_list(&mut c.side, k, at) } else { move_entry(&mut c.side, k, at) }
                }
            });
        } else if let Ok(l) = v.get::<gdk::FileList>() {
            let p: Vec<PathBuf> = l.files().into_iter().filter_map(|f| f.path()).filter(|p| p.is_dir() && !vault::inside(p)).collect();
            if p.is_empty() {
                return false;
            }
            config::set(|c| {
                c.side.splice(at..at, p.into_iter().map(Side::folder));
            });
            win.toast(tr("pinned"));
        }
        // rebuilt once the drag is over: the dragged row is part of it
        let win = win.clone();
        glib::idle_add_local_once(move || win.side_changed());
        true
    });
    ui.side_scroll.add_controller(t);
}
