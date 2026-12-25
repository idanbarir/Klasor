//! Small building blocks shared by the windows.

use crate::config;
use crate::i18n::tr;
use crate::icons::Glyph;
use gtk::prelude::*;
use gtk::{gdk, glib, pango};
use std::rc::Rc;

pub fn hbox(gap: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Horizontal, gap)
}
pub fn vbox(gap: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Vertical, gap)
}
pub fn css<W: IsA<gtk::Widget>>(w: W, c: &str) -> W {
    c.split(' ').filter(|c| !c.is_empty()).for_each(|c| w.add_css_class(c));
    w
}
pub fn label(t: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(t));
    l.set_xalign(0.);
    l
}
/// A label for names: cut with "…" when there is no room.
pub fn name_label(t: &str) -> gtk::Label {
    let l = label(t);
    l.set_ellipsize(pango::EllipsizeMode::End);
    l.set_halign(gtk::Align::Start);
    l
}
pub fn wrap_label(t: &str) -> gtk::Label {
    let l = label(t);
    l.set_wrap(true);
    l.set_wrap_mode(pango::WrapMode::WordChar);
    l
}
pub fn spacer() -> gtk::Box {
    let b = hbox(0);
    b.set_hexpand(true);
    b
}
pub fn sep(class: &str) -> gtk::Box {
    css(hbox(0), class)
}
pub fn clear(b: &gtk::Box) {
    while let Some(c) = b.first_child() {
        b.remove(&c);
    }
}
pub fn describe(w: &impl IsA<gtk::Accessible>, t: &str) {
    w.update_property(&[gtk::accessible::Property::Label(t)]);
}
/// A button with an icon, a visible text or just a tooltip, and an action.
pub fn button(icon: &str, text: Option<&str>, tip: &str, f: impl Fn() + 'static) -> gtk::Button {
    let b = gtk::Button::new();
    let h = hbox(8);
    if !icon.is_empty() {
        h.append(&Glyph::new(icon));
    }
    if let Some(t) = text {
        let l = name_label(t);
        l.add_css_class("txt");
        h.append(&l);
    }
    b.set_child(Some(&h));
    if !tip.is_empty() {
        if text != Some(tip) {
            b.set_tooltip_text(Some(tip));
        }
        describe(&b, tip.split(" (").next().unwrap());
    }
    b.connect_clicked(move |_| f());
    b
}
pub fn on_click(w: &impl IsA<gtk::Widget>, btn: u32, f: impl Fn(&gtk::GestureClick, i32, f64, f64) + 'static) {
    let g = gtk::GestureClick::new();
    g.set_button(btn);
    g.connect_pressed(f);
    w.add_controller(g);
}

pub type Act = Rc<dyn Fn()>;
pub enum Row {
    Do { icon: String, text: String, key: &'static str, on: bool, act: Act },
    Sep,
    Head(String),
}
pub fn item(icon: &'static str, text: impl Into<String>, key: &'static str, act: impl Fn() + 'static) -> Row {
    Row::Do { icon: icon.into(), text: text.into(), key, on: true, act: Rc::new(act) }
}
pub fn item_if(on: bool, icon: &'static str, text: impl Into<String>, key: &'static str, act: impl Fn() + 'static) -> Row {
    Row::Do { icon: icon.into(), text: text.into(), key, on, act: Rc::new(act) }
}
/// Shows a menu at a point of `at`.
pub fn menu(at: &impl IsA<gtk::Widget>, x: f64, y: f64, rows: Vec<Row>) {
    let b = vbox(0);
    let pop = pop_at(at, x, y, &b);
    let (icons, keys) = config::get(|c| (c.menu_icons, c.menu_keys));
    let mut last_sep = true;
    let n = rows.len();
    for (i, r) in rows.into_iter().enumerate() {
        match r {
            Row::Head(t) => {
                let l = css(label(&t), "dim small bold");
                l.set_margin_start(10);
                l.set_margin_bottom(3);
                b.append(&l);
            }
            Row::Sep => {
                if !last_sep && i + 1 < n {
                    b.append(&sep("hsep"));
                }
                last_sep = true;
            }
            Row::Do { icon, text, key, on, act } => {
                last_sep = false;
                let h = hbox(10);
                if icons || icon == "ok" {
                    h.append(&Glyph::new(&icon));
                }
                let l = label(&text);
                l.set_hexpand(true);
                h.append(&l);
                if keys && !key.is_empty() {
                    let k = css(label(key), "dim small");
                    k.set_margin_start(24);
                    h.append(&k);
                }
                let w = css(gtk::Button::new(), "mi");
                w.set_child(Some(&h));
                w.set_sensitive(on);
                let pop = pop.downgrade();
                w.connect_clicked(move |_| {
                    if let Some(p) = pop.upgrade() {
                        p.popdown();
                    }
                    // after the menu is gone, so that focus lands where the action puts it
                    let act = act.clone();
                    glib::idle_add_local_once(move || act());
                });
                b.append(&w);
            }
        }
    }
    pop.popup();
}
/// A box that opens at a point of `at`, for a menu or something like it.
pub fn pop_at(at: &impl IsA<gtk::Widget>, x: f64, y: f64, b: &gtk::Box) -> gtk::Popover {
    let pop = gtk::Popover::new();
    pop.set_has_arrow(false);
    if let Some(root) = at.root().and_then(|r| r.downcast::<gtk::Window>().ok()).and_then(|w| w.child()) {
        let p = at.compute_point(&root, &gtk::graphene::Point::new(x as f32, y as f32)).unwrap_or(gtk::graphene::Point::zero());
        pop.set_parent(&root);
        pop.set_halign(if root.direction() == gtk::TextDirection::Rtl { gtk::Align::End } else { gtk::Align::Start });
        pop.set_pointing_to(Some(&gdk::Rectangle::new(p.x() as i32, p.y() as i32, 1, 1)));
    } else {
        pop.set_parent(at);
    }
    pop.set_position(gtk::PositionType::Bottom);
    // long menus on short windows scroll instead of being cut off
    let s = gtk::ScrolledWindow::new();
    s.set_hscrollbar_policy(gtk::PolicyType::Never);
    s.set_propagate_natural_height(true);
    s.set_propagate_natural_width(true);
    s.set_max_content_height(900);
    s.set_child(Some(b));
    pop.set_child(Some(&s));
    let before = at.root().and_then(|r| r.focus()).map(|f| f.downgrade());
    pop.connect_closed(move |p| {
        // give the keyboard back to whatever had it
        if let Some(f) = before.as_ref().and_then(|f| f.upgrade()).filter(|f| f.is_mapped()) {
            f.grab_focus();
        }
        let p = p.clone();
        glib::idle_add_local_once(move || p.unparent());
    });
    pop
}
pub fn menu_under(w: &impl IsA<gtk::Widget>, rows: Vec<Row>) {
    let x = if w.direction() == gtk::TextDirection::Rtl { w.width() } else { 0 };
    menu(w, x as f64, w.height() as f64 + 4., rows);
}

pub struct Dialog {
    pub window: gtk::Window,
    pub body: gtk::Box,
    pub buttons: gtk::Box,
}
impl Dialog {
    /// A question with a heading and an explanation.
    pub fn ask(parent: &impl IsA<gtk::Window>, title: &str, note: &str) -> Dialog {
        let d = Dialog::new(parent, title, 460);
        let l = wrap_label(note);
        l.set_width_chars(36);
        l.set_max_width_chars(46);
        d.body.append(&l);
        d
    }
    pub fn button(&self, text: &str, class: &str, f: impl Fn() + 'static) -> gtk::Button {
        let w = self.window.clone();
        let b = css(button("", Some(text), "", move || { w.close(); f() }), class);
        self.buttons.append(&b);
        b
    }
    pub fn new(parent: &impl IsA<gtk::Window>, title: &str, width: i32) -> Dialog {
        let w = css(gtk::Window::new(), "klasor");
        w.set_transient_for(Some(parent));
        w.set_modal(true);
        w.set_title(Some(title));
        w.set_default_width(width);
        w.set_direction(parent.upcast_ref::<gtk::Window>().direction());
        let h = gtk::HeaderBar::new();
        h.set_title_widget(Some(&css(name_label(title), "title")));
        w.set_titlebar(Some(&h));
        let all = vbox(16);
        for f in [gtk::Box::set_margin_top, gtk::Box::set_margin_bottom, gtk::Box::set_margin_start, gtk::Box::set_margin_end] {
            f(&all, 20);
        }
        let (body, buttons) = (vbox(8), css(hbox(8), "bt"));
        body.set_vexpand(true);
        all.append(&body);
        all.append(&buttons);
        w.set_child(Some(&all));
        esc(&w);
        Dialog { window: w, body, buttons }
    }
    /// The main button; Enter presses it too.
    pub fn go(&self, text: &str, f: impl Fn() + 'static) {
        let w = self.window.clone();
        let b = css(button("", Some(text), "", move || { f(); w.close() }), "go");
        self.buttons.append(&b);
        self.window.set_default_widget(Some(&b));
    }
    pub fn cancel(&self) {
        let w = self.window.clone();
        self.buttons.append(&button("", Some(tr("cancel")), "", move || w.close()));
    }
}
pub fn esc(w: &gtk::Window) {
    let k = gtk::EventControllerKey::new();
    let weak = w.downgrade();
    k.connect_key_pressed(move |_, key, _, _| {
        if key == gdk::Key::Escape {
            if let Some(w) = weak.upgrade() {
                w.close();
            }
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    w.add_controller(k);
}
pub fn field(e: &gtk::Entry) -> gtk::Box {
    let b = css(hbox(4), "field");
    e.set_hexpand(true);
    e.set_has_frame(false);
    b.append(e);
    b
}
/// Label on one side, value on the other.
pub fn facts(rows: &[(String, String)]) -> gtk::Grid {
    let g = gtk::Grid::new();
    g.set_row_spacing(7);
    g.set_column_spacing(14);
    for (i, (a, b)) in rows.iter().enumerate() {
        let a = css(label(a), "dim");
        a.set_valign(gtk::Align::Start);
        g.attach(&a, 0, i as i32, 1, 1);
        let b = wrap_label(b);
        b.set_width_chars(12);
        b.set_hexpand(true);
        b.set_halign(gtk::Align::Start);
        g.attach(&b, 1, i as i32, 1, 1);
    }
    g
}
