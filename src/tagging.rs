//! Tags in the window: marks beside names, putting them on files, and
//! making and changing the tags themselves.

use crate::config::{self, Tag};
use crate::i18n::{tr, trn};
use crate::icons::{self, Glyph};
use crate::ui::*;
use crate::window::Win;
use crate::{dialogs, format, system, tags, theme, work};
use gtk::prelude::*;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

/// The tag's icon in its colour.
pub fn mark(t: &Tag, size: i32) -> gtk::Widget {
    let g = css(t.icon.as_deref().and_then(|i| icons::chosen(i, size)).unwrap_or_else(|| Glyph::sized("dot", size).upcast()), "tagmark");
    if let Some(c) = &t.color {
        g.add_css_class(&theme::hue(c));
    }
    g
}
/// Fills the place beside a name with the marks of its tags.
pub fn marks(b: &gtk::Box, raw: &[String]) {
    clear(b);
    let v = if raw.is_empty() || !config::get(|c| c.tag_marks) { vec![] } else { tags::shown(raw) };
    b.set_visible(!v.is_empty());
    if v.is_empty() {
        return;
    }
    v.iter().take(4).for_each(|t| b.append(&mark(t, 15)));
    if v.len() > 4 {
        b.append(&css(label(&format!("+{}", v.len() - 4)), "dim small"));
    }
    b.set_tooltip_text(Some(&tags::words(raw)));
}

/// May these get tags? What lies in an archive or in the trash does not.
pub fn fits(w: &Rc<Win>) -> bool {
    w.pick.is_none() && !w.in_archive() && !w.in_trash()
}
/// The tags with a check box each, and a line to write a new one.
/// Stays open, so that a file can get several.
pub fn choose(w: &Rc<Win>, at: &gtk::Widget, x: f64, y: f64) {
    let s = w.tab().selected();
    if s.is_empty() || !fits(w) {
        return;
    }
    let paths: Vec<PathBuf> = s.iter().map(|e| e.path.clone()).collect();
    let known = tags::known();
    let b = css(vbox(0), "colpick tagpick");
    let head = match &s[..] {
        [e] => format::isolate(&e.name),
        _ => crate::i18n::count("item1", "items", s.len()),
    };
    let h = css(name_label(&head), "bold");
    h.set_max_width_chars(26);
    b.append(&h);
    let list = vbox(0);
    let row = {
        let (w, paths, list) = (w.clone(), paths.clone(), list.clone());
        move |t: &Tag, n: usize| {
            let c = gtk::CheckButton::new();
            let h = hbox(8);
            h.append(&mark(t, 18));
            let l = name_label(&t.label());
            l.set_max_width_chars(26);
            h.append(&l);
            c.set_child(Some(&h));
            describe(&c, &t.label());
            c.set_active(n == paths.len());
            c.set_inconsistent(n > 0 && n < paths.len());
            let (w, paths, name) = (w.clone(), paths.clone(), t.name.clone());
            c.connect_toggled(move |c| {
                // some of them have it: the first press gives it to all
                if c.is_inconsistent() {
                    c.set_inconsistent(false);
                    if !c.is_active() {
                        return c.set_active(true);
                    }
                }
                work::tag(&w, paths.clone(), &name, c.is_active());
            });
            list.append(&c);
        }
    };
    for t in config::get(|c| c.tags.clone()) {
        row(&t, s.iter().filter(|e| known.has(&e.tags, &t.name)).count());
    }
    b.append(&list);
    b.append(&sep("hsep"));
    let e = gtk::Entry::new();
    e.set_placeholder_text(Some(tr("tg_type")));
    describe(&e, tr("tg_type"));
    b.append(&field(&e));
    let pop = pop_at(at, x, y, &b);
    let (w2, p2) = (w.clone(), pop.clone());
    let w3 = w.clone();
    e.connect_activate(move |e| {
        let name = tags::clean(&e.text());
        if name.is_empty() {
            return;
        }
        e.set_text("");
        // typed again: the one that is there already
        let there = same(&name, None);
        let t = there.clone().unwrap_or_else(|| {
            let t = Tag { name: name.clone(), color: Some(next_color()), ..Tag::default() };
            config::set(|c| c.tags.push(t.clone()));
            t
        });
        if there.is_none() {
            work::tag(&w2, paths.clone(), &t.name, true);
            row(&t, paths.len());
            w2.side_changed();
        } else {
            work::tag(&w2, paths.clone(), &t.name, true);
            p2.popdown();
        }
    });
    let bar = hbox(4);
    bar.set_margin_top(4);
    let (w, p) = (w.clone(), pop.clone());
    bar.append(&css(button("", Some(tr("tg_all")), "", move || {
        p.popdown();
        let w = w.clone();
        gtk::glib::idle_add_local_once(move || dialogs::settings(&w, "s_tags"));
    }), "lk"));
    b.append(&bar);
    // the file list was filled anew meanwhile, so the focus is given back by hand
    let w = w3;
    pop.connect_closed(move |_| {
        let w = w.clone();
        gtk::glib::idle_add_local_once(move || if w.window.is_active() { w.tab().focus() });
    });
    pop.popup();
}
/// Another tag with this name, as the user reads it or as it is on files.
fn same(name: &str, but: Option<&str>) -> Option<Tag> {
    let n = name.to_lowercase();
    config::get(|c| c.tags.iter().find(|t| Some(t.name.as_str()) != but && (t.label().to_lowercase() == n || t.name.to_lowercase() == n)).cloned())
}
/// The colour that the fewest tags have.
fn next_color() -> String {
    config::get(|c| theme::HUES.iter().min_by_key(|h| c.tags.iter().filter(|t| t.color.as_deref() == Some(h.0)).count()).unwrap().0.into())
}

/// Name, colour and icon of a new tag, or of one there is.
pub fn edit(w: &Rc<Win>, parent: &gtk::Window, old: Option<Tag>, then: impl Fn() + 'static) {
    let d = Dialog::new(parent, tr(if old.is_some() { "tg_edit" } else { "tg_new" }), 460);
    let t = Rc::new(RefCell::new(old.clone().unwrap_or_else(|| Tag { color: Some(next_color()), ..Tag::default() })));
    let head = |k: &str| {
        let l = css(label(tr(k)), "bold");
        l.set_margin_top(8);
        d.body.append(&l);
    };
    head("name");
    let e = gtk::Entry::new();
    e.set_text(&if old.is_some() { t.borrow().label() } else { String::new() });
    e.set_activates_default(true);
    describe(&e, tr("name"));
    d.body.append(&field(&e));
    let wrong = css(wrap_label(tr("tg_there")), "bad small");
    wrong.set_visible(false);
    d.body.append(&wrong);
    // the mark as it will be
    let shown = css(hbox(0), "pickicon");
    let show = {
        let (t, shown) = (t.clone(), shown.clone());
        move || {
            clear(&shown);
            shown.append(&mark(&t.borrow(), 26));
        }
    };
    show();
    head("color");
    let (t2, s2) = (t.clone(), show.clone());
    let now = t.borrow().color.clone();
    d.body.append(&dialogs::colors(now, move |c| {
        t2.borrow_mut().color = c;
        // a colour of the user's own has to be in the style before it is seen
        theme::try_color(t2.borrow().color.as_deref());
        s2();
    }));
    head("icon");
    let line = hbox(12);
    line.append(&shown);
    let (t2, pw, e2) = (t.clone(), d.window.clone(), e.clone());
    let b = css(button("", Some(tr("tg_icon")), "", move || {
        let (t3, s3) = (t2.clone(), show.clone());
        let now = t2.borrow().icon.clone();
        dialogs::pick_icon(pw.upcast_ref(), &e2.text(), "dot", now, false, move |i| {
            t3.borrow_mut().icon = i;
            s3();
        });
    }), "seg");
    b.set_valign(gtk::Align::Center);
    line.append(&b);
    d.body.append(&line);
    let (w, e2) = (w.clone(), e.clone());
    let was = old.as_ref().map(|t| t.name.clone());
    let was2 = was.clone();
    d.go(tr("save"), move || {
        let mut new = t.borrow().clone();
        let typed = tags::clean(&e2.text());
        if new.label() != typed {
            new.key = None;
            new.name = typed;
        }
        save(&w, was2.clone(), new);
        then();
    });
    d.cancel();
    let go = d.buttons.first_child();
    let check = move |e: &gtk::Entry| {
        let n = tags::clean(&e.text());
        let there = !n.is_empty() && same(&n, was.as_deref()).is_some();
        wrong.set_visible(there);
        if let Some(g) = &go {
            g.set_sensitive(!n.is_empty() && !there);
        }
    };
    check(&e);
    e.connect_changed(check);
    d.window.present();
    e.grab_focus();
}
fn save(w: &Rc<Win>, was: Option<String>, mut new: Tag) {
    let renamed = was.clone().filter(|n| *n != new.name);
    if let Some(n) = &renamed {
        new.was.retain(|x| *x != new.name);
        new.was.push(n.clone());
    }
    let known = tags::known();
    let name = new.name.clone();
    config::set(|c| match was.and_then(|n| c.tags.iter_mut().find(|t| t.name == n)) {
        Some(t) => *t = new,
        None => c.tags.push(new),
    });
    if let Some(n) = renamed {
        w.follow(&tags::page(&n), &tags::page(&name));
        work::rename_tag(w, known, n, name);
    }
    w.apply();
}
/// Takes a tag out of Klasor. Nothing is written on the files, so making it
/// again brings it back to them.
pub fn remove(w: &Rc<Win>, parent: &gtk::Window, t: &Tag, then: impl Fn() + 'static) {
    let n = tags::known().files(std::slice::from_ref(&t.name), None).len();
    let d = Dialog::ask(parent, &trn("tg_remove_ask", format::isolate(&t.label())), &if n == 0 { String::new() } else { trn("tg_remove_note", format::group(n)) });
    d.go(tr("cancel"), || {});
    let (w, name) = (w.clone(), t.name.clone());
    d.button(tr("tg_remove"), "bad", move || {
        config::set(|c| c.tags.retain(|t| t.name != name));
        w.leave(&tags::page(&name));
        w.apply();
        then();
    });
    d.window.present();
}
/// Ready-made tags that are not there now, and a new one.
pub fn add_menu(w: &Rc<Win>, at: &gtk::Widget, parent: &gtk::Window, then: impl Fn() + Clone + 'static) {
    let mut r = vec![];
    let (a, p, t) = (w.clone(), parent.clone(), then.clone());
    r.push(item("plus", tr("tg_new"), "", move || edit(&a, &p, None, t.clone())));
    let gone: Vec<Tag> = config::ready_tags().into_iter().filter(|t| same(&t.name, None).is_none() && same(&t.label(), None).is_none()).collect();
    if gone.is_empty() {
        return edit(w, parent, None, then);
    }
    r.push(Row::Sep);
    r.push(Row::Head(tr("tg_ready").into()));
    for t in gone {
        let (w, then) = (w.clone(), then.clone());
        let icon = t.icon.as_deref().unwrap_or("").trim_start_matches("glyph:").to_string();
        r.push(Row::Do { icon, text: t.label(), key: "", on: true, act: Rc::new(move || {
            // files that had it get it back under the name it has now
            config::set(|c| {
                c.tags.push(t.clone());
            });
            w.apply();
            then();
        }) });
    }
    menu(at, 0., at.height() as f64 + 4., r);
}
/// The right-click menu of a tag in the sidebar.
pub fn context(w: &Rc<Win>, t: &Tag, at: &gtk::Widget, x: f64, y: f64) {
    let on = |f: fn(&Rc<Win>, &Tag)| {
        let (w, t) = (w.clone(), t.clone());
        move || f(&w, &t)
    };
    let mut r = vec![item("l/tag", tr("open"), "", on(|w, t| w.go(&tags::page(&t.name))))];
    if w.pick.is_none() {
        r.push(item("plus", tr("open_tab"), "", on(|w, t| w.new_tab(tags::page(&t.name), true))));
        r.push(Row::Sep);
        r.push(item("ren", tr("tg_edit"), "", on(|w, t| edit(w, w.window.upcast_ref(), Some(t.clone()), || {}))));
        r.push(item("plus", tr("tg_new"), "", on(|w, _| edit(w, w.window.upcast_ref(), None, || {}))));
        r.push(item("trash", tr("tg_remove"), "", on(|w, t| remove(w, w.window.upcast_ref(), t, || {}))));
        r.push(Row::Sep);
        r.push(item("x", tr("hide_side"), "", on(|w, t| {
            config::set(|c| c.tags.iter_mut().filter(|x| x.name == t.name).for_each(|x| x.off = true));
            w.side_changed();
            w.toast(tr("tg_hidden"));
        })));
        r.push(item("set", tr("tg_all"), "", on(|w, _| dialogs::settings(w, "s_tags"))));
    }
    menu(at, x, y, r);
}
/// The tags that the sidebar shows.
pub fn in_side() -> Vec<Tag> {
    config::get(|c| c.tags.iter().filter(|t| !t.off).cloned().collect())
}
/// Shows the list of a tag from anywhere.
pub fn here(w: &Rc<Win>) -> Option<Tag> {
    system::is_list(&w.dir()).then(|| tags::get(tags::of_page(&w.dir())?)).flatten()
}
