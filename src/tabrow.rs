//! The row of tabs. A pulled tab follows the pointer, and the others slide
//! aside for it. The list of tabs changes only once it was let go and stands
//! in its new place.

use crate::i18n::rtl;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{glib, graphene, gsk};
use std::cell::{Cell, RefCell};

const GAP: f64 = 3.;

/// The left edges of tabs that stand in this order.
fn places(wide: &[f64], order: &[usize], room: f64, rtl: bool) -> Vec<f64> {
    let mut v = vec![0.; wide.len()];
    let mut x = 0.;
    for &i in order {
        v[i] = if rtl { room - x - wide[i] } else { x };
        x += wide[i] + GAP;
    }
    v
}
/// The order with one tab in another place.
fn moved(n: usize, i: usize, to: usize) -> Vec<usize> {
    let mut v: Vec<usize> = (0..n).filter(|k| *k != i).collect();
    v.insert(to.min(v.len()), i);
    v
}
/// The place nearest to where the pulled tab is now.
fn nearest(wide: &[f64], i: usize, x: f64, room: f64, rtl: bool) -> usize {
    let off = |k: usize| (places(wide, &moved(wide.len(), i, k), room, rtl)[i] - x).abs();
    (0..wide.len()).min_by(|a, b| off(*a).total_cmp(&off(*b))).unwrap_or(i)
}

#[derive(Clone, Copy)]
struct Held {
    i: usize,
    to: usize,
    /// The pointer within what is in view of the row, and within the tab.
    x: f64,
    grab: f64,
    dropped: bool,
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct TabRow {
        pub(super) held: Cell<Option<Held>>,
        /// Where the tabs are drawn while one is pulled: their left edges.
        pub(super) at: RefCell<Vec<f64>>,
        pub(super) wide: RefCell<Vec<f64>>,
        pub(super) last: Cell<i64>,
        pub(super) done: RefCell<Option<Box<dyn Fn(usize, usize)>>>,
    }
    #[glib::object_subclass]
    impl ObjectSubclass for TabRow {
        const NAME: &'static str = "KlasorTabRow";
        type Type = super::TabRow;
        type ParentType = gtk::Box;
    }
    impl ObjectImpl for TabRow {
        fn constructed(&self) {
            self.parent_constructed();
            // it places its tabs by itself
            self.obj().set_layout_manager(None::<gtk::LayoutManager>);
        }
    }
    impl WidgetImpl for TabRow {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::ConstantSize
        }
        fn measure(&self, o: gtk::Orientation, _: i32) -> (i32, i32, i32, i32) {
            let v: Vec<_> = self.obj().tabs().iter().map(|t| t.measure(o, -1)).collect();
            if o == gtk::Orientation::Vertical {
                return (v.iter().map(|m| m.0).max().unwrap_or(0), v.iter().map(|m| m.1).max().unwrap_or(0), -1, -1);
            }
            let gaps = GAP as i32 * (v.len() as i32 - 1).max(0);
            (v.iter().map(|m| m.0).sum::<i32>() + gaps, v.iter().map(|m| m.1).sum::<i32>() + gaps, -1, -1)
        }
        fn size_allocate(&self, w: i32, h: i32, _: i32) {
            let tabs = self.obj().tabs();
            let m: Vec<_> = tabs.iter().map(|t| t.measure(gtk::Orientation::Horizontal, -1)).collect();
            let gaps = GAP * (tabs.len() as f64 - 1.).max(0.);
            let (min, nat): (i32, i32) = (m.iter().map(|x| x.0).sum(), m.iter().map(|x| x.1).sum());
            // what there is beyond the least is shared by what each would like
            let part = if nat > min { ((w as f64 - gaps - min as f64) / (nat - min) as f64).clamp(0., 1.) } else { 0. };
            let wide: Vec<f64> = m.iter().map(|x| (x.0 as f64 + (x.1 - x.0) as f64 * part).floor()).collect();
            let mut at = self.at.borrow_mut();
            if self.held.get().is_none() || at.len() != wide.len() {
                self.held.set(None);
                *at = places(&wide, &(0..wide.len()).collect::<Vec<_>>(), w as f64, rtl());
            }
            for (i, t) in tabs.iter().enumerate() {
                t.allocate(wide[i] as i32, h, -1, Some(gsk::Transform::new().translate(&graphene::Point::new(at[i].round() as f32, 0.))));
            }
            self.wide.replace(wide);
        }
        fn snapshot(&self, s: &gtk::Snapshot) {
            let (w, held) = (self.obj(), self.held.get().map(|h| h.i));
            let tabs = w.tabs();
            // the pulled one goes over the others
            tabs.iter().enumerate().filter(|(i, _)| Some(*i) != held).for_each(|(_, t)| w.snapshot_child(t, s));
            if let Some(t) = held.and_then(|i| tabs.get(i)) {
                w.snapshot_child(t, s);
            }
        }
    }
    impl BoxImpl for TabRow {}
}

glib::wrapper! {
    pub struct TabRow(ObjectSubclass<imp::TabRow>) @extends gtk::Box, gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Orientable;
}

impl TabRow {
    /// `done` hears which tab was pulled, and to which place.
    pub fn new(done: impl Fn(usize, usize) + 'static) -> Self {
        let r: Self = glib::Object::new();
        r.imp().done.replace(Some(Box::new(done)));
        let g = gtk::GestureDrag::new();
        // before the buttons in the tabs
        g.set_propagation_phase(gtk::PropagationPhase::Capture);
        let me = r.downgrade();
        g.connect_drag_update(move |g, dx, dy| {
            let (Some(r), Some((x, _))) = (me.upgrade(), g.start_point()) else { return };
            let h = &r.imp().held;
            match h.get() {
                Some(now) if !now.dropped => h.set(Some(Held { x: x + dx - r.scrolled(), ..now })),
                None => {
                    // The title bar around it moves the window from a certain
                    // distance on. The tab has to be faster, in any direction.
                    let far = (r.settings().gtk_dnd_drag_threshold() as f64 / 2.).clamp(1., 4.);
                    if dx.hypot(dy) >= far && r.take(x, x + dx) {
                        g.set_state(gtk::EventSequenceState::Claimed);
                    }
                }
                _ => {}
            }
        });
        let me = r.downgrade();
        // this comes after a cancelled pull as well
        g.connect_drag_end(move |_, _, _| {
            let Some(r) = me.upgrade() else { return };
            if let Some(h) = r.imp().held.get() {
                r.imp().held.set(Some(Held { dropped: true, ..h }));
            }
        });
        r.add_controller(g);
        r
    }
    fn tabs(&self) -> Vec<gtk::Widget> {
        std::iter::successors(self.first_child(), |c| c.next_sibling()).collect()
    }
    /// Is a tab being pulled now, or on its way to its place?
    pub fn busy(&self) -> bool {
        self.imp().held.get().is_some()
    }
    fn port(&self) -> Option<gtk::Adjustment> {
        self.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>().map(|s| s.hadjustment())
    }
    fn scrolled(&self) -> f64 {
        self.port().map_or(0., |a| a.value())
    }
    fn take(&self, from: f64, x: f64) -> bool {
        let p = self.imp();
        let (at, wide) = (p.at.borrow(), p.wide.borrow());
        // the only tab moves the window, as there is nowhere else to go
        let Some(i) = (0..at.len()).find(|i| from >= at[*i] && from < at[*i] + wide[*i]).filter(|_| at.len() > 1) else { return false };
        p.held.set(Some(Held { i, to: i, x: x - self.scrolled(), grab: from - at[i], dropped: false }));
        if let Some(t) = self.tabs().get(i) {
            t.add_css_class("held");
        }
        p.last.set(0);
        self.add_tick_callback(|r, c| r.tick(c.frame_time()));
        true
    }
    /// One picture of the movement.
    fn tick(&self, now: i64) -> glib::ControlFlow {
        let p = self.imp();
        let Some(mut h) = p.held.get() else { return glib::ControlFlow::Break };
        let was = p.last.replace(now);
        let dt = if was == 0 { 16. } else { ((now - was) as f64 / 1000.).clamp(1., 50.) };
        let calm = !self.settings().is_gtk_enable_animations();
        let part = if calm { 1. } else { 1. - (-dt / 50.).exp() };
        let room = self.width() as f64;
        let (mut at, wide) = (p.at.borrow_mut(), p.wide.borrow());
        if !h.dropped {
            // at the ends of the row more tabs come into view
            if let Some(a) = self.port() {
                let over = (h.x - (a.page_size() - 30.)).max(0.) + (h.x - 30.).min(0.);
                if over != 0. {
                    a.set_value(a.value() + over.clamp(-30., 30.) * dt / 50.);
                }
            }
            at[h.i] = (h.x + self.scrolled() - h.grab).clamp(0., (room - wide[h.i]).max(0.));
            h.to = nearest(&wide, h.i, at[h.i], room, rtl());
            p.held.set(Some(h));
        }
        let goal = places(&wide, &moved(wide.len(), h.i, h.to), room, rtl());
        let mut still = true;
        for (k, x) in at.iter_mut().enumerate().filter(|(k, _)| h.dropped || *k != h.i) {
            *x += (goal[k] - *x) * part;
            if (goal[k] - *x).abs() < 0.5 { *x = goal[k] } else { still = false }
        }
        drop((at, wide));
        self.queue_allocate();
        if !h.dropped || !still {
            return glib::ControlFlow::Continue;
        }
        // The row is drawn anew with the tabs in their order. Until then they
        // stay as they are.
        let r = self.downgrade();
        glib::idle_add_local_once(move || {
            let Some(r) = r.upgrade() else { return };
            r.imp().held.set(None);
            let done = r.imp().done.borrow();
            if let Some(f) = &*done {
                f(h.i, h.to);
            }
        });
        glib::ControlFlow::Break
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_tab_goes_to_the_nearest_place() {
        let w = [100., 100., 100., 100.];
        let room = 409.;
        assert_eq!(places(&w, &[0, 1, 2, 3], room, false), [0., 103., 206., 309.]);
        assert_eq!(places(&w, &[0, 1, 2, 3], room, true), [309., 206., 103., 0.]);
        assert_eq!(moved(4, 0, 2), [1, 2, 0, 3]);
        assert_eq!(moved(4, 3, 0), [3, 0, 1, 2]);
        // half way over a neighbour it takes that place
        assert_eq!([0., 50., 53., 160., 400.].map(|x| nearest(&w, 0, x, room, false)), [0, 0, 1, 2, 3]);
        assert_eq!([309., 260., 250., 0.].map(|x| nearest(&w, 0, x, room, true)), [0, 0, 1, 3]);
        // tabs of other widths
        assert_eq!(places(&[50., 200., 80.], &[1, 0, 2], 336., false), [203., 0., 256.]);
    }
}
