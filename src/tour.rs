//! A short tour of the window, offered once and always there in the guide.

use crate::config;
use crate::i18n::tr;
use crate::ui::*;
use crate::window::Win;
use gtk::prelude::*;
use gtk::{gdk, glib};
use std::cell::Cell;
use std::rc::Rc;

/// The parts of the window, in order, and what is said about each.
const STEPS: &[(&str, &str)] = &[("side", "to_side"), ("tabs", "to_tabs"), ("search", "to_search"), ("view", "to_view"), ("split", "to_split"), ("undo", "to_undo"), ("settings", "to_settings")];

/// Asks someone who is here for the first time.
pub fn offer(w: &Rc<Win>) {
    if w.pick.is_some() || config::get(|c| c.knows_tour) {
        return;
    }
    config::set(|c| c.knows_tour = true);
    let d = Dialog::ask(&w.window, tr("to_title"), tr("to_note"));
    let w = w.clone();
    d.go(tr("gd_tour"), move || {
        let w = w.clone();
        glib::idle_add_local_once(move || start(&w));
    });
    d.button(tr("left_later"), "", || {});
    d.window.present();
}
pub fn start(w: &Rc<Win>) {
    // on a window with one tour at a time
    let over = w.part("").1;
    if std::iter::successors(over.first_child(), |x| x.next_sibling()).any(|x| x.widget_name() == "tour") {
        return;
    }
    let p = css(gtk::Popover::new(), "tour");
    p.set_widget_name("tour");
    p.set_autohide(false);
    p.set_parent(&over);
    let (text, at) = (wrap_label(""), css(label(""), "dim small"));
    text.set_width_chars(34);
    text.set_max_width_chars(40);
    let v = vbox(12);
    for f in [gtk::Box::set_margin_top, gtk::Box::set_margin_bottom, gtk::Box::set_margin_start, gtk::Box::set_margin_end] {
        f(&v, 8);
    }
    v.append(&text);
    let r = css(hbox(8), "bt");
    let n = Rc::new(Cell::new(0));
    let show = {
        let (w, p, text, at, n) = (Rc::downgrade(w), p.downgrade(), text.clone(), at.clone(), n.clone());
        Rc::new(move |next: gtk::Button| {
            let (Some(w), Some(p)) = (w.upgrade(), p.upgrade()) else { return };
            // a part that is hidden now is passed over
            let found = (n.get()..STEPS.len()).find_map(|i| {
                let (part, over) = w.part(STEPS[i].0);
                Some((i, part?.compute_bounds(&over)?))
            });
            let Some((i, b)) = found else { return p.popdown() };
            n.set(i + 1);
            text.set_text(tr(STEPS[i].1));
            at.set_text(&crate::format::ltr(&format!("{} / {}", i + 1, STEPS.len())));
            next.set_label(tr(if i + 1 == STEPS.len() { "to_end" } else { "look_next" }));
            let side = STEPS[i].0 == "side";
            // the sidebar is tall: its upper part is pointed at, from beside it
            let h = if side { b.height().min(160.) } else { b.height() };
            p.set_pointing_to(Some(&gdk::Rectangle::new(b.x() as i32, b.y() as i32, b.width() as i32, h as i32)));
            p.set_position(match (side, crate::i18n::rtl()) {
                (false, _) => gtk::PositionType::Bottom,
                (_, true) => gtk::PositionType::Left,
                _ => gtk::PositionType::Right,
            });
            p.popup();
            next.grab_focus();
        })
    };
    let next = css(gtk::Button::with_label(""), "go");
    let s = show.clone();
    next.connect_clicked(move |b| s(b.clone()));
    let q = p.downgrade();
    let stop = button("", Some(tr("to_stop")), "", move || if let Some(p) = q.upgrade() { p.popdown() });
    r.append(&next);
    r.append(&stop);
    r.append(&spacer());
    r.append(&at);
    v.append(&r);
    p.set_child(Some(&v));
    let k = gtk::EventControllerKey::new();
    let q = p.downgrade();
    k.connect_key_pressed(move |_, key, _, _| {
        if key != gdk::Key::Escape {
            return glib::Propagation::Proceed;
        }
        if let Some(p) = q.upgrade() {
            p.popdown();
        }
        glib::Propagation::Stop
    });
    p.add_controller(k);
    let w2 = w.clone();
    p.connect_closed(move |p| {
        let p = p.clone();
        w2.tab().focus();
        glib::idle_add_local_once(move || p.unparent());
    });
    show(next);
}
