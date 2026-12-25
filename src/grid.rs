//! Draws a sheet. A sheet can have a hundred thousand cells, so they are not
//! widgets of their own: only those in view are drawn. The letters over the
//! columns and the numbers of the rows stay in place.

use crate::find::Terms;
use crate::format;
use crate::sheet::{letters, Sheet};
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene, pango};
use std::cell::{Cell, OnceCell};

const ROW: f32 = 30.;
const PAD: f32 = 8.;

pub struct Content {
    pub sheet: Sheet,
    terms: Terms,
    /// The columns on show: their number, where each begins, and how wide it is.
    cols: Vec<(usize, f32, f32)>,
    /// The width of the numbers of the rows.
    head: f32,
    wide: f32,
}
impl Content {
    fn new(sheet: Sheet, terms: Terms) -> Self {
        let head = 24. + sheet.rows.last().map_or(1, |r| r.0.to_string().len()) as f32 * 9.;
        let mut x = head;
        let mut cols = vec![];
        for i in (0..sheet.wide()).filter(|i| !sheet.hide.contains(i)) {
            let most = sheet.rows.iter().filter_map(|r| r.1.get(i)).map(|c| c.text.chars().take(60).count() as f32 * if c.num || c.bold { 10. } else { 8.5 }).fold(0., f32::max);
            // a number that is cut would be read as another number
            let w = (most + 24.).clamp(56., 340.);
            cols.push((i, x, w));
            x += w;
        }
        Content { sheet, terms, cols, head, wide: x }
    }
    fn high(&self) -> f32 {
        ROW * (self.sheet.rows.len() + 1) as f32
    }
    /// The first cell with the words that were searched for.
    pub fn hit(s: &Sheet, t: &Terms) -> Option<(usize, usize)> {
        s.rows.iter().enumerate().find_map(|(i, r)| Some((i, r.1.iter().position(|c| !c.text.is_empty() && !t.spans(&c.text).is_empty())?)))
    }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Grid {
        pub of: OnceCell<Content>,
        pub port: glib::WeakRef<gtk::ScrolledWindow>,
        pub placed: Cell<bool>,
    }
    #[glib::object_subclass]
    impl ObjectSubclass for Grid {
        const NAME: &'static str = "KlasorGrid";
        type Type = super::Grid;
        type ParentType = gtk::Widget;
        fn class_init(k: &mut Self::Class) {
            k.set_css_name("sheet");
        }
    }
    impl ObjectImpl for Grid {}
    impl Grid {
        /// What is in view, in the widget's own places.
        pub fn view(&self) -> Option<(f32, f32, f32, f32)> {
            let p = self.port.upgrade()?;
            let (h, v) = (p.hadjustment(), p.vadjustment());
            // where it really stands: scrolling rounds to whole pixels
            let o = p.compute_point(&*self.obj(), &graphene::Point::new(0., 0.))?;
            Some((o.x(), o.y(), h.page_size() as f32, v.page_size() as f32))
        }
        /// Where something `w` wide goes that begins `x` after the first edge.
        pub fn side(&self, x: f32, w: f32) -> f32 {
            if self.of.get().is_some_and(|c| c.sheet.rtl) { self.obj().width() as f32 - x - w } else { x }
        }
    }
    impl WidgetImpl for Grid {
        fn measure(&self, o: gtk::Orientation, _: i32) -> (i32, i32, i32, i32) {
            let z = self.of.get().map_or(0., |c| if o == gtk::Orientation::Horizontal { c.wide } else { c.high() }) as i32;
            (z, z, -1, -1)
        }
        #[allow(deprecated)]
        fn snapshot(&self, s: &gtk::Snapshot) {
            let (Some(c), Some((vx, vy, vw, vh))) = (self.of.get(), self.view()) else { return };
            let w = self.obj();
            let ink = w.color();
            let named = |n: &str| w.style_context().lookup_color(n).unwrap_or(ink);
            let (line, bar, dim) = (named("k_line"), named("k_bar"), named("k_dim"));
            let rtl = c.sheet.rtl;
            let rect = graphene::Rect::new;
            let write = |t: &str, x: f32, y: f32, wide: f32, end: bool, bold: bool, ink: &gdk::RGBA, back: Option<&gdk::RGBA>| {
                let l = w.create_pango_layout(Some(t));
                if bold {
                    let a = pango::AttrList::new();
                    a.insert(pango::AttrInt::new_weight(pango::Weight::Bold));
                    l.set_attributes(Some(&a));
                }
                let room = (wide - PAD * 2.).max(1.);
                l.set_ellipsize(pango::EllipsizeMode::End);
                l.set_single_paragraph_mode(true);
                l.set_width((room * pango::SCALE as f32) as i32);
                l.set_auto_dir(false);
                let (tw, th) = l.pixel_size();
                // the layout itself starts from its left
                l.set_alignment(pango::Alignment::Left);
                l.set_width((room.min(tw as f32 + 1.) * pango::SCALE as f32) as i32);
                let left = end == rtl;
                let at = x + PAD + if left { 0. } else { (room - tw as f32).max(0.) };
                if let Some(b) = back {
                    s.append_color(b, &rect(at - 3., y + 4., (tw as f32).min(room) + 6., ROW - 8.));
                }
                s.save();
                s.translate(&graphene::Point::new(at.round(), (y + (ROW - th as f32) / 2.).round()));
                s.append_layout(&l, ink);
                s.restore();
            };
            // in view
            let rows = ((vy / ROW) as usize).min(c.sheet.rows.len())..(((vy + vh) / ROW) as usize + 1).min(c.sheet.rows.len());
            let cols: Vec<(usize, f32, f32)> = c.cols.iter().map(|(i, x, w)| (*i, self.side(*x, *w), *w)).filter(|(_, x, w)| x + w > vx && *x < vx + vw).collect();
            let dark = crate::theme::dark();
            let rgb = |a: u32| gdk::RGBA::new((a >> 16 & 255) as f32 / 255., (a >> 8 & 255) as f32 / 255., (a & 255) as f32 / 255., 1.);
            let (found, on_found) = if dark { (rgb(0x6b5510), rgb(0xffffff)) } else { (rgb(0xffe38a), rgb(0x1c1c1c)) };
            s.push_clip(&rect(vx, vy, vw, vh));
            let end = rows.end as f32 * ROW + ROW;
            for n in rows.clone() {
                let (y, r) = ((n + 1) as f32 * ROW, &c.sheet.rows[n]);
                for (i, x, wide) in &cols {
                    let Some(cell) = r.1.get(*i).filter(|c| !c.text.is_empty()) else { continue };
                    let t: String = cell.text.chars().take(200).map(|c| if c.is_control() { ' ' } else { c }).collect();
                    let hit = !c.terms.none() && !c.terms.spans(&t).is_empty();
                    // a cell without letters goes with the direction of the sheet
                    let t = if cell.num { format::ltr(&t) } else { t };
                    write(&t, *x, y, *wide, cell.num, cell.bold, if hit { &on_found } else { &ink }, hit.then_some(&found));
                }
                s.append_color(&line, &rect(vx, y + ROW - 1., vw, 1.));
            }
            for (_, x, wide) in &cols {
                s.append_color(&line, &rect(if rtl { *x } else { x + wide - 1. }, vy, 1., end - vy));
            }
            // the numbers and the letters stay
            let hx = if rtl { vx + vw - c.head } else { vx };
            s.append_color(&bar, &rect(hx, vy, c.head, end - vy));
            for n in rows {
                let y = (n + 1) as f32 * ROW;
                write(&c.sheet.rows[n].0.to_string(), hx, y, c.head, true, false, &dim, None);
                s.append_color(&line, &rect(hx, y + ROW - 1., c.head, 1.));
            }
            s.append_color(&bar, &rect(vx, vy, vw, ROW));
            for (i, x, wide) in &cols {
                let l = letters(*i);
                let half = (wide - 9. * l.len() as f32) / 2. - PAD;
                write(&l, x + if rtl { 0. } else { half.max(0.) }, vy, wide - half.max(0.), false, false, &dim, None);
                s.append_color(&line, &rect(if rtl { *x } else { x + wide - 1. }, vy, 1., ROW));
            }
            s.append_color(&bar, &rect(hx, vy, c.head, ROW));
            s.append_color(&line, &rect(vx, vy + ROW - 1., vw, 1.));
            s.append_color(&line, &rect(if rtl { hx } else { hx + c.head - 1. }, vy, 1., end - vy));
            s.pop();
        }
        fn query_tooltip(&self, x: i32, y: i32, _: bool, t: &gtk::Tooltip) -> bool {
            let (Some(c), Some((_, vy, _, _))) = (self.of.get(), self.view()) else { return false };
            if (y as f32) < vy + ROW {
                return false;
            }
            let row = ((y as f32 / ROW) as usize).checked_sub(1).and_then(|i| c.sheet.rows.get(i));
            let col = c.cols.iter().find(|(_, a, w)| (self.side(*a, *w)..self.side(*a, *w) + w).contains(&(x as f32)));
            // only what does not fit
            let Some(cell) = row.zip(col).and_then(|(r, c)| r.1.get(c.0)).filter(|x| x.text.contains('\n') || x.text.chars().count() as f32 * 7. > col.map_or(0., |c| c.2)) else { return false };
            t.set_text(Some(&cell.text.chars().take(1500).collect::<String>()));
            true
        }
    }
}
glib::wrapper! {
    pub struct Grid(ObjectSubclass<imp::Grid>) @extends gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}
/// The sheet in a window of its own that scrolls, at the words that were
/// searched for or else at the first cell.
pub fn show(sheet: &Sheet, terms: &Terms) -> gtk::ScrolledWindow {
    let g: Grid = glib::Object::new();
    let to = (!terms.none()).then(|| Content::hit(sheet, terms)).flatten();
    let _ = g.imp().of.set(Content::new(sheet.clone(), terms.clone()));
    g.set_has_tooltip(true);
    let p = gtk::ScrolledWindow::new();
    p.set_vexpand(true);
    p.set_child(Some(&g));
    g.imp().port.set(Some(&p));
    for a in [p.hadjustment(), p.vadjustment()] {
        let g2 = g.downgrade();
        a.connect_value_changed(move |_| if let Some(g) = g2.upgrade() { g.queue_draw() });
        let g2 = g.downgrade();
        a.connect_changed(move |a| {
            let Some(g) = g2.upgrade() else { return };
            // once, as soon as there are sizes; not in the middle of layout
            if a.page_size() > 1. && !g.imp().placed.replace(true) {
                let g = g.downgrade();
                glib::idle_add_local_once(move || if let Some(g) = g.upgrade() { place(&g, to) });
            }
        });
    }
    p
}
fn place(g: &Grid, to: Option<(usize, usize)>) {
    let i = g.imp();
    let (Some(c), Some((_, _, vw, vh)), Some(p)) = (i.of.get(), i.view(), i.port.upgrade()) else { return };
    let (x, w) = to.and_then(|t| c.cols.iter().find(|x| x.0 == t.1)).map_or((0., 0.), |x| (x.1, x.2));
    // already in view without scrolling sideways?
    let x = if x + w < vw { 0. } else { x - vw * 0.4 };
    p.hadjustment().set_value(i.side(x, vw).max(0.) as f64);
    p.vadjustment().set_value(to.map_or(0., |t| (t.0 + 1) as f32 * ROW - vh * 0.4).max(0.) as f64);
    g.queue_draw();
}
