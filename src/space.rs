//! "What takes up space": a folder as rectangles by size, beside a list from
//! the largest to the smallest.

use crate::files::Entry;
use crate::i18n::{count, rtl, tr, trn};
use crate::icons::{FileIcon, Glyph};
use crate::scan::{self, Node, Progress, What};
use crate::ui::*;
use crate::window::Win;
use crate::{format, system, theme, work};
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, gio, glib, graphene, gsk, pango};
use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use std::time::Duration;

/// One rectangle.
pub struct Tile {
    at: scan::Rect,
    /// From the folder on show down to it.
    way: Vec<usize>,
    name: String,
    size: u64,
    what: What,
    kind: format::Kind,
    /// Its contents are drawn inside it.
    open: bool,
}
fn mix(a: [f64; 3], b: [f64; 3], k: f64) -> [f64; 3] {
    [0, 1, 2].map(|i| a[i] * k + b[i] * (1. - k))
}
/// The colour of a kind of file, pale enough to write on.
fn tint(k: &format::Kind) -> [f64; 3] {
    let c = [16, 8, 0].map(|b| (k.color >> b & 255) as f64 / 255.);
    if theme::dark() { mix(c, [0.16; 3], 0.52) } else { mix(c, [1.; 3], 0.36) }
}
type Make = Box<dyn Fn(f64, f64) -> Vec<Tile>>;

mod imp {
    use super::*;
    #[derive(Default)]
    pub struct Map {
        pub make: RefCell<Option<Make>>,
        pub tiles: RefCell<Vec<Tile>>,
        pub was: Cell<(i32, i32)>,
        pub over: Cell<Option<usize>>,
        /// The one that is marked in the list.
        pub on: Cell<Option<usize>>,
        pub drawn: RefCell<Option<Box<dyn Fn()>>>,
    }
    #[glib::object_subclass]
    impl ObjectSubclass for Map {
        const NAME: &'static str = "KlasorMap";
        type Type = super::Map;
        type ParentType = gtk::Widget;
        fn class_init(k: &mut Self::Class) {
            k.set_css_name("sizemap");
            k.set_accessible_role(gtk::AccessibleRole::Img);
        }
    }
    impl ObjectImpl for Map {}
    impl WidgetImpl for Map {
        fn measure(&self, _: gtk::Orientation, _: i32) -> (i32, i32, i32, i32) {
            (260, 400, -1, -1)
        }
        fn snapshot(&self, s: &gtk::Snapshot) {
            let o = self.obj();
            let now = (o.width(), o.height());
            if self.was.replace(now) != now {
                let t = self.make.borrow().as_ref().map(|m| m(now.0 as f64, now.1 as f64)).unwrap_or_default();
                self.tiles.replace(t);
                self.over.set(None);
                if let Some(f) = &*self.drawn.borrow() {
                    f();
                }
            }
            let (bg, ink, fold) = (theme::color("bg"), theme::color("ink"), theme::color("fold"));
            let dark = theme::dark();
            let rgba = |c: [f64; 3]| gdk::RGBA::new(c[0] as f32, c[1] as f32, c[2] as f32, 1.);
            let rect = |r: scan::Rect, m: f64| graphene::Rect::new((r[0] + m) as f32, (r[1] + m) as f32, (r[2] - 2. * m).max(0.5) as f32, (r[3] - 2. * m).max(0.5) as f32);
            let layout = o.create_pango_layout(None);
            layout.set_ellipsize(pango::EllipsizeMode::End);
            layout.set_single_paragraph_mode(true);
            // names and sizes begin on the same side, whatever their language
            layout.set_auto_dir(false);
            let bold = pango::AttrList::new();
            bold.insert(pango::AttrInt::new_weight(pango::Weight::Semibold));
            let text = |t: &str, r: scan::Rect, y: f64, b: bool| {
                layout.set_width(((r[2] - 12.) * pango::SCALE as f64) as i32);
                layout.set_attributes(b.then_some(&bold));
                layout.set_text(t);
                s.save();
                s.translate(&graphene::Point::new((r[0] + 6.) as f32, (r[1] + y) as f32));
                s.append_layout(&layout, &rgba(ink));
                s.restore();
            };
            layout.set_text("א");
            let line = layout.pixel_size().1 as f64;
            for t in self.tiles.borrow().iter() {
                let base = match t.what {
                    What::Dir => mix(fold, bg, if t.open { if dark { 0.3 } else { 0.25 } } else if dark { 0.55 } else { 0.5 }),
                    What::Rest => mix(ink, bg, 0.13),
                    What::File => tint(&t.kind),
                };
                s.append_color(&rgba(base), &rect(t.at, 1.));
                let [_, _, w, h] = t.at;
                if w > 56. && h > line + 4. {
                    text(&t.name, t.at, 3., t.what == What::Dir);
                    if !t.open && w > 78. && h > line * 2. + 8. {
                        text(&format::size(t.size), t.at, 3. + line, false);
                    }
                }
            }
            let (acc, tiles) = (theme::color("acc"), self.tiles.borrow());
            for (i, width) in [(self.on.get(), 3.), (self.over.get(), 2.)] {
                if let Some(t) = i.and_then(|i| tiles.get(i)) {
                    let c = rgba(if width == 3. { acc } else { ink });
                    s.append_border(&gsk::RoundedRect::from_rect(rect(t.at, 0.), 2.), &[width; 4], &[c; 4]);
                }
            }
        }
    }
}
glib::wrapper! {
    pub struct Map(ObjectSubclass<imp::Map>) @extends gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}
impl Map {
    fn new() -> Map {
        glib::Object::new()
    }
    /// The innermost rectangle at a point.
    fn hit(&self, x: f64, y: f64) -> Option<usize> {
        self.imp().tiles.borrow().iter().rposition(|t| x >= t.at[0] && x < t.at[0] + t.at[2] && y >= t.at[1] && y < t.at[1] + t.at[3])
    }
    fn renew(&self) {
        self.imp().was.set((0, 0));
        self.queue_draw();
    }
}

struct Space {
    w: Rc<Win>,
    window: gtk::Window,
    root: PathBuf,
    crumbs: gtk::Box,
    up: gtk::Button,
    again: gtk::Button,
    stack: gtk::Stack,
    wait: gtk::Label,
    map: Map,
    store: gio::ListStore,
    sel: gtk::SingleSelection,
    list: gtk::ListView,
    info: gtk::Label,
    legend: gtk::FlowBox,
    sum: gtk::Label,
    flash: gtk::Box,
    flash_text: gtk::Label,
    tree: RefCell<Option<Node>>,
    /// The folder on show, from the root.
    here: RefCell<Vec<usize>>,
    progress: RefCell<Arc<Progress>>,
    /// Sent to the trash from here, and what was in fact taken away.
    asked: RefCell<Vec<PathBuf>>,
    gone: RefCell<Vec<(PathBuf, Node)>>,
}
thread_local!(static OPEN: RefCell<Vec<Weak<Space>>> = RefCell::default());

/// Files were moved somewhere in the app: are those that left from here gone?
pub fn changed() {
    let all: Vec<Rc<Space>> = OPEN.with_borrow_mut(|v| {
        v.retain(|s| s.strong_count() > 0);
        v.iter().filter_map(|s| s.upgrade()).collect()
    });
    all.iter().for_each(|s| s.changed());
}

type Line = (usize, String, bool, String, u64, f64);

pub fn open(w: &Rc<Win>, dir: &Path) {
    let root = dir.canonicalize().unwrap_or(dir.into());
    let window = css(gtk::Window::new(), "klasor");
    window.set_transient_for(Some(&w.window));
    window.set_destroy_with_parent(true);
    window.set_default_size(w.window.width().clamp(760, 1240), w.window.height().clamp(520, 820));
    window.set_direction(w.window.direction());
    window.set_title(Some(&format!("{}: {}", tr("space"), system::title(&root))));
    let h = gtk::HeaderBar::new();
    h.set_title_widget(Some(&css(name_label(tr("space")), "title")));
    window.set_titlebar(Some(&h));

    let me: Rc<RefCell<Weak<Space>>> = Rc::default();
    let act = |f: fn(&Rc<Space>)| {
        let me = me.clone();
        move || if let Some(s) = me.borrow().upgrade() { f(&s) }
    };
    let up = button("up", None, &format!("{} (Backspace)", tr("up")), act(|s| s.up()));
    let again = button("refresh", None, &format!("{} (F5)", tr("sp_again")), act(|s| s.start()));
    let crumbs = css(hbox(1), "field");
    crumbs.set_hexpand(true);
    let nav = css(hbox(6), "nav");
    nav.append(&up);
    nav.append(&crumbs);
    nav.append(&again);

    let store = gio::ListStore::new::<glib::BoxedAnyObject>();
    let sel = gtk::SingleSelection::new(Some(store.clone()));
    sel.set_autoselect(false);
    sel.set_can_unselect(true);
    let list = css(gtk::ListView::new(Some(sel.clone()), Some(rows(&me))), "sizes");
    describe(&list, tr("sp_list"));
    let sc = gtk::ScrolledWindow::new();
    sc.set_hscrollbar_policy(gtk::PolicyType::Never);
    sc.set_child(Some(&list));
    sc.set_size_request(330, -1);
    let map = Map::new();
    describe(&map, tr("space"));
    map.set_hexpand(true);
    map.set_vexpand(true);
    let info = name_label("");
    info.set_ellipsize(pango::EllipsizeMode::Middle);
    let legend = gtk::FlowBox::new();
    legend.set_selection_mode(gtk::SelectionMode::None);
    legend.set_max_children_per_line(20);
    legend.set_column_spacing(4);
    let side = vbox(6);
    for f in [gtk::Box::set_margin_top, gtk::Box::set_margin_bottom, gtk::Box::set_margin_start, gtk::Box::set_margin_end] {
        f(&side, 12);
    }
    side.append(&map);
    side.append(&info);
    side.append(&legend);
    let both = hbox(0);
    both.append(&sc);
    both.append(&sep("vline"));
    both.append(&side);

    let wait = gtk::Label::new(None);
    wait.set_justify(gtk::Justification::Center);
    let spin = gtk::Spinner::new();
    spin.set_size_request(36, 36);
    spin.start();
    let busy = vbox(16);
    busy.set_valign(gtk::Align::Center);
    busy.append(&spin);
    busy.append(&wait);
    let stack = gtk::Stack::new();
    stack.set_vexpand(true);
    stack.add_named(&busy, Some("busy"));
    stack.add_named(&both, Some("map"));

    let sum = css(name_label(""), "dim small");
    sum.set_hexpand(true);
    let flash_text = css(name_label(""), "small");
    let flash = hbox(6);
    flash.append(&flash_text);
    flash.append(&css(button("", Some(tr("undo")), "", act(|s| work::undo(&s.w))), "link small bold"));
    flash.set_visible(false);
    let foot = css(hbox(12), "stat");
    foot.append(&sum);
    foot.append(&flash);
    let all = vbox(0);
    all.append(&nav);
    all.append(&stack);
    all.append(&foot);
    window.set_child(Some(&all));

    let s = Rc::new(Space {
        w: w.clone(),
        window: window.clone(),
        root,
        crumbs,
        up,
        again,
        stack,
        wait,
        map,
        store,
        sel,
        list,
        info,
        legend,
        sum,
        flash,
        flash_text,
        tree: RefCell::default(),
        here: RefCell::default(),
        progress: RefCell::default(),
        asked: RefCell::default(),
        gone: RefCell::default(),
    });
    me.replace(Rc::downgrade(&s));
    OPEN.with_borrow_mut(|v| v.push(Rc::downgrade(&s)));
    s.wire();
    s.start();
    window.present();
}

/// The lines of the list.
fn rows(me: &Rc<RefCell<Weak<Space>>>) -> gtk::SignalListItemFactory {
    let f = gtk::SignalListItemFactory::new();
    let me = me.clone();
    f.connect_setup(move |_, o| {
        let o = o.downcast_ref::<gtk::ListItem>().unwrap();
        let h = hbox(10);
        h.append(&FileIcon::new(24));
        let v = vbox(4);
        v.set_hexpand(true);
        let t = hbox(8);
        let n = name_label("");
        n.set_ellipsize(pango::EllipsizeMode::Middle);
        n.set_hexpand(true);
        t.append(&n);
        t.append(&css(label(""), "dim"));
        v.append(&t);
        v.append(&css(gtk::ProgressBar::new(), "usage"));
        h.append(&v);
        let (o2, me) = (o.downgrade(), me.clone());
        on_click(&h, 3, move |g, _, x, y| {
            let (Some(s), Some(i)) = (me.borrow().upgrade(), o2.upgrade().map(|o| o.position())) else { return };
            s.sel.set_selected(i);
            if let Some(k) = s.picked() {
                s.menu(&g.widget().unwrap(), x, y, vec![k]);
            }
        });
        o.set_child(Some(&h));
    });
    f.connect_bind(|_, o| {
        let o = o.downcast_ref::<gtk::ListItem>().unwrap();
        let x = o.item().and_downcast::<glib::BoxedAnyObject>().unwrap();
        let (_, name, dir, ext, size, part) = &*x.borrow::<Line>();
        let i = o.child().and_then(|h| h.first_child()).and_downcast::<FileIcon>().unwrap();
        if *dir { i.set_dir() } else { i.set_file(ext, None) }
        let v = i.next_sibling().unwrap();
        let n = v.first_child().and_then(|t| t.first_child()).and_downcast::<gtk::Label>().unwrap();
        n.set_text(name);
        n.next_sibling().and_downcast::<gtk::Label>().unwrap().set_text(&format::size(*size));
        v.last_child().and_downcast::<gtk::ProgressBar>().unwrap().set_fraction(*part);
    });
    f
}

impl Space {
    fn wire(self: &Rc<Self>) {
        let me = Rc::downgrade(self);
        self.map.imp().make.replace(Some(Box::new(move |w, h| me.upgrade().map(|s| s.tiles(w, h)).unwrap_or_default())));
        let me = Rc::downgrade(self);
        self.map.imp().drawn.replace(Some(Box::new(move || {
            // widgets may not change while others are being drawn
            let me = me.clone();
            glib::idle_add_local_once(move || if let Some(s) = me.upgrade() { s.tell() });
        })));
        let me = Rc::downgrade(self);
        self.sel.connect_selected_notify(move |_| if let Some(s) = me.upgrade() { s.mark() });
        let me = Rc::downgrade(self);
        self.list.connect_activate(move |_, _| if let Some(s) = me.upgrade() {
            if let Some(k) = s.picked() {
                s.enter(&[k]);
            }
        });
        let m = gtk::EventControllerMotion::new();
        let me = Rc::downgrade(self);
        let over = move |i: Option<usize>| {
            let Some(s) = me.upgrade() else { return };
            if s.map.imp().over.replace(i) != i {
                s.map.queue_draw();
                s.map.set_cursor_from_name(i.is_some().then_some("pointer"));
                s.say();
            }
        };
        let (map, o2) = (self.map.downgrade(), over.clone());
        m.connect_motion(move |_, x, y| if let Some(m) = map.upgrade() { o2(m.hit(x, y)) });
        m.connect_leave(move |_| over(None));
        self.map.add_controller(m);
        let me = Rc::downgrade(self);
        on_click(&self.map, 1, move |_, _, x, y| {
            let Some(s) = me.upgrade() else { return };
            let way = s.map.hit(x, y).map(|i| s.map.imp().tiles.borrow()[i].way.clone());
            if let Some(way) = way {
                s.enter(&way);
            }
        });
        let me = Rc::downgrade(self);
        on_click(&self.map, 3, move |_, _, x, y| {
            let Some(s) = me.upgrade() else { return };
            let way = s.map.hit(x, y).map(|i| s.map.imp().tiles.borrow()[i].way.clone());
            if let Some(way) = way {
                s.menu(&s.map, x, y, way);
            }
        });
        // the window's handlers keep `self` alive for as long as it is open
        let k = gtk::EventControllerKey::new();
        k.set_propagation_phase(gtk::PropagationPhase::Capture);
        let s = self.clone();
        k.connect_key_pressed(move |_, key, code, m| if s.key(key, code, m) { glib::Propagation::Stop } else { glib::Propagation::Proceed });
        self.window.add_controller(k);
        let s = self.clone();
        self.window.connect_close_request(move |_| {
            s.progress.borrow().stop.store(true, Relaxed);
            glib::Propagation::Proceed
        });
    }
    fn key(self: &Rc<Self>, key: gdk::Key, code: u32, m: gdk::ModifierType) -> bool {
        use gdk::Key as K;
        let (ctrl, alt) = (m.contains(gdk::ModifierType::CONTROL_MASK), m.contains(gdk::ModifierType::ALT_MASK));
        match key {
            K::Escape => self.window.close(),
            K::F5 => self.start(),
            K::BackSpace => self.up(),
            K::Up if alt => self.up(),
            K::Delete | K::KP_Delete => if let Some(k) = self.picked() { self.trash(&[k]) },
            _ if ctrl => match crate::keys::letter(key, code) {
                Some('z') => work::undo(&self.w),
                Some('w') => self.window.close(),
                _ => return false,
            },
            _ => return false,
        }
        true
    }
    /// Weighs everything, again if need be.
    fn start(self: &Rc<Self>) {
        let p = Arc::new(Progress::default());
        self.progress.replace(p.clone()).stop.store(true, Relaxed);
        self.stack.set_visible_child_name("busy");
        self.again.set_sensitive(false);
        self.up.set_sensitive(false);
        self.gone.take();
        self.asked.take();
        self.flash.set_visible(false);
        self.sum.set_text("");
        clear(&self.crumbs);
        let l = css(name_label(&system::title(&self.root)), "bold");
        l.set_margin_start(9);
        self.crumbs.append(&l);
        self.wait.set_text(tr("sp_wait"));
        let (me, p2) = (Rc::downgrade(self), p.clone());
        glib::timeout_add_local(Duration::from_millis(200), move || {
            let Some(s) = me.upgrade() else { return glib::ControlFlow::Break };
            if !Arc::ptr_eq(&s.progress.borrow(), &p2) || p2.stop.load(Relaxed) || s.again.is_sensitive() {
                return glib::ControlFlow::Break;
            }
            let (n, b) = (p2.files.load(Relaxed), p2.bytes.load(Relaxed));
            if n > 0 {
                s.wait.set_text(&format!("{}\n{}, {}", tr("sp_wait"), files(n), format::size(b)));
            }
            glib::ControlFlow::Continue
        });
        let (tx, rx) = async_channel::bounded(1);
        let (root, p2) = (self.root.clone(), p.clone());
        // folders within folders within folders need a deep stack
        let t = std::thread::Builder::new().stack_size(128 << 20).spawn(move || {
            let _ = tx.send_blocking(scan::scan(&root, &p2));
        });
        if t.is_err() {
            return self.wait.set_text(tr("sp_failed"));
        }
        let me = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let r = rx.recv().await.ok().flatten();
            let Some(s) = me.upgrade().filter(|s| Arc::ptr_eq(&s.progress.borrow(), &p)) else { return };
            s.again.set_sensitive(true);
            let Some(n) = r else { return };
            // after a second look, the same folder
            let names = s.tree.borrow().as_ref().map(|t| t.names(&s.here.borrow())).unwrap_or_default();
            s.here.replace(n.way(&names));
            s.tree.replace(Some(n));
            s.stack.set_visible_child_name("map");
            s.show(None);
        });
    }
    fn path(&self, way: &[usize]) -> Option<PathBuf> {
        let t = self.tree.borrow();
        Some(t.as_ref()?.names(&[&self.here.borrow()[..], way].concat()).iter().fold(self.root.clone(), |p, n| p.join(n)))
    }
    fn what(&self, way: &[usize]) -> Option<What> {
        let t = self.tree.borrow();
        t.as_ref()?.at(&[&self.here.borrow()[..], way].concat()).map(|n| n.what)
    }
    /// The marked line, as its place in the folder.
    fn picked(&self) -> Option<usize> {
        let x = self.sel.selected_item().and_downcast::<glib::BoxedAnyObject>()?;
        let k = x.borrow::<Line>().0;
        Some(k)
    }
    fn up(self: &Rc<Self>) {
        if self.stack.visible_child_name().as_deref() != Some("map") {
            return;
        }
        let k = self.here.borrow_mut().pop();
        if k.is_some() {
            self.show(k);
        }
    }
    /// Into a folder; a file is marked in the folder it is in.
    fn enter(self: &Rc<Self>, way: &[usize]) {
        let Some(what) = self.what(way) else { return };
        let Some((&last, dirs)) = way.split_last() else { return };
        let (dirs, mark) = if what == What::Dir { (way, None) } else { (dirs, Some(last)) };
        if dirs.is_empty() {
            return self.select(last);
        }
        self.here.borrow_mut().extend(dirs);
        self.show(mark);
    }
    fn select(&self, k: usize) {
        let i = (0..self.store.n_items()).find(|i| self.store.item(*i).and_downcast::<glib::BoxedAnyObject>().is_some_and(|x| x.borrow::<Line>().0 == k));
        if let Some(i) = i {
            self.list.scroll_to(i, gtk::ListScrollFlags::SELECT | gtk::ListScrollFlags::FOCUS, None);
        }
    }
    fn show(self: &Rc<Self>, mark: Option<usize>) {
        let t = self.tree.borrow();
        let Some((t, n)) = t.as_ref().and_then(|t| Some((t, t.at(&self.here.borrow())?))) else { return };
        let top = n.kids.first().map_or(1, |k| k.size.max(1)) as f64;
        let v: Vec<glib::BoxedAnyObject> = n.kids.iter().enumerate().map(|(i, k)| glib::BoxedAnyObject::new((i, name(k), k.what == What::Dir, ext(k), k.size, k.size as f64 / top))).collect();
        self.sel.set_selected(gtk::INVALID_LIST_POSITION);
        self.store.splice(0, self.store.n_items(), &v);
        let mut s = vec![files(n.files), format::size(n.size)];
        let locked = self.progress.borrow().locked.load(Relaxed);
        if locked > 0 {
            s.push(count("sp_locked1", "sp_locked", locked as usize));
        }
        self.sum.set_text(&s.join("   "));
        self.up.set_sensitive(!self.here.borrow().is_empty());
        // the way here
        clear(&self.crumbs);
        let names = t.names(&self.here.borrow());
        let deep = names.len();
        for i in 0..=deep {
            if deep > 5 && i > 0 && i < deep - 3 {
                if i == 1 {
                    self.crumbs.append(&css(label("…"), "dim"));
                }
                continue;
            }
            if i > 0 {
                self.crumbs.append(&css(Glyph::sized(if rtl() { "back" } else { "fwd" }, 14), "dim"));
            }
            let title = if i == 0 { system::title(&self.root) } else { names[i - 1].to_string_lossy().into_owned() };
            let me = Rc::downgrade(self);
            let b = button("", Some(&format::isolate(&title)), "", move || {
                // after the click is over: the buttons are made anew
                let me = me.clone();
                glib::idle_add_local_once(move || {
                    let Some(s) = me.upgrade() else { return };
                    let from = s.here.borrow().get(i).copied();
                    s.here.borrow_mut().truncate(i);
                    s.show(from);
                });
            });
            if i == deep {
                b.add_css_class("bold");
            }
            self.crumbs.append(&b);
        }
        self.map.renew();
        match mark {
            Some(k) => self.select(k),
            None if !v.is_empty() => {
                self.list.scroll_to(0, gtk::ListScrollFlags::NONE, None);
                self.list.grab_focus();
            }
            None => {}
        }
        self.say();
    }
    fn tiles(&self, w: f64, h: f64) -> Vec<Tile> {
        let t = self.tree.borrow();
        let mut out = vec![];
        if let Some(n) = t.as_ref().and_then(|t| t.at(&self.here.borrow())) {
            lay(n, [0., 0., w, h], &mut vec![], &mut out);
        }
        if rtl() {
            // the largest begins on the side where reading begins
            out.iter_mut().for_each(|t| t.at[0] = w - t.at[0] - t.at[2]);
        }
        out
    }
    /// The rectangles are new: what their colours mean, and the marked one.
    fn tell(&self) {
        while let Some(c) = self.legend.first_child() {
            self.legend.remove(&c);
        }
        let tiles = self.map.imp().tiles.borrow();
        let mut sums: Vec<(format::Kind, f64)> = vec![];
        for t in tiles.iter().filter(|t| t.what == What::File) {
            match sums.iter_mut().find(|k| k.0.key == t.kind.key) {
                Some(k) => k.1 += t.at[2] * t.at[3],
                None => sums.push((t.kind, t.at[2] * t.at[3])),
            }
        }
        sums.sort_by(|a, b| b.1.total_cmp(&a.1));
        for (k, _) in sums.iter().take(7) {
            let h = hbox(5);
            let i = gtk::DrawingArea::new();
            i.set_size_request(13, 13);
            i.set_valign(gtk::Align::Center);
            let c = tint(k);
            i.set_draw_func(move |_, cr, _, _| {
                cr.set_source_rgb(c[0], c[1], c[2]);
                let _ = cr.paint();
            });
            h.append(&i);
            h.append(&css(label(tr(k.key)), "dim small"));
            let c = gtk::FlowBoxChild::new();
            c.set_focusable(false);
            c.set_child(Some(&h));
            self.legend.append(&c);
        }
        drop(tiles);
        self.mark();
    }
    fn mark(&self) {
        let k = self.picked();
        let i = k.and_then(|k| self.map.imp().tiles.borrow().iter().position(|t| t.way == [k]));
        self.map.imp().on.set(i);
        self.map.queue_draw();
        self.say();
    }
    /// The line under the map: what is under the pointer, or else marked.
    fn say(&self) {
        let way = self.map.imp().over.get().and_then(|i| self.map.imp().tiles.borrow().get(i).map(|t| t.way.clone())).or(self.picked().map(|k| vec![k]));
        let t = self.tree.borrow();
        let s = t.as_ref().and_then(|t| t.at(&self.here.borrow())).map(|h| {
            let Some((way, n)) = way.and_then(|w| Some((w.clone(), h.at(&w)?))) else { return tr("sp_hint").to_string() };
            let mut names: Vec<String> = h.names(&way).iter().map(|n| format::isolate(&n.to_string_lossy())).collect();
            if n.what == What::Rest {
                names.pop();
                names.push(name(n));
            }
            let part = n.size as f64 * 100. / h.size.max(1) as f64;
            let part = if part >= 1. { format!("{part:.0}%") } else { "<1%".into() };
            let mut s = format!("{}   {}   {}", names.join(if rtl() { " ‹ " } else { " › " }), format::size(n.size), format::ltr(&part));
            if n.what == What::Dir {
                s += &format!("   {}", files(n.files));
            }
            s
        });
        self.info.set_text(&s.unwrap_or_default());
    }
    fn menu(self: &Rc<Self>, at: &impl IsA<gtk::Widget>, x: f64, y: f64, way: Vec<usize>) {
        let Some(what) = self.what(&way) else { return };
        let on = |f: fn(&Rc<Space>, &[usize])| {
            let (s, way) = (self.clone(), way.clone());
            move || f(&s, &way)
        };
        let mut r = vec![];
        if what == What::Dir {
            r.push(item("folder", tr("sp_enter"), "Enter", on(|s, w| s.enter(w))));
        }
        r.push(item("open", tr("sp_show"), "", on(|s, way| {
            let rest = s.what(way) == Some(What::Rest);
            let Some(p) = s.path(if rest { &way[..way.len() - 1] } else { way }) else { return };
            if rest { s.w.show_folder(p) } else { s.w.show_files(vec![p]) }
            s.w.window.present();
        })));
        if what != What::Rest {
            r.push(item("info", tr("properties"), "", on(|s, w| if let Some(p) = s.path(w) { crate::dialogs::properties(&s.w, &Entry::new(p)) })));
            r.push(Row::Sep);
            r.push(item("trash", tr("to_trash"), "Delete", on(|s, w| s.trash(w))));
        }
        menu(at, x, y, r);
    }
    fn trash(self: &Rc<Self>, way: &[usize]) {
        if matches!(self.what(way), None | Some(What::Rest)) {
            return;
        }
        if let Some(p) = self.path(way) {
            self.asked.borrow_mut().push(p.clone());
            work::trash(&self.w, vec![p]);
        }
    }
    fn changed(self: &Rc<Self>) {
        let names = |p: &Path| -> Vec<OsString> { p.strip_prefix(&self.root).map(|r| r.iter().map(Into::into).collect()).unwrap_or_default() };
        let there = |p: &Path| p.symlink_metadata().is_ok();
        let Some(mut t) = self.tree.take() else { return };
        let here = t.names(&self.here.borrow());
        let mut new = false;
        self.asked.borrow_mut().retain(|p| {
            if there(p) {
                return true;
            }
            if let Some(n) = t.remove(&names(p)) {
                self.gone.borrow_mut().push((p.clone(), n));
                new = true;
            }
            false
        });
        // brought back by undo
        for (p, n) in self.gone.take() {
            let mut at = names(&p);
            at.pop();
            if !there(&p) {
                self.gone.borrow_mut().push((p, n));
            } else if t.insert(&at, n).is_ok() {
                self.asked.borrow_mut().push(p);
                new = true;
            }
        }
        self.here.replace(t.way(&here));
        self.tree.replace(Some(t));
        if new {
            self.show(None);
            let g = self.gone.borrow();
            self.flash.set_visible(!g.is_empty());
            self.flash_text.set_text(&trn("sp_gone", format::size(g.iter().map(|x| x.1.size).sum())));
        }
    }
}

fn files(n: u64) -> String {
    if n == 1 { tr("sp_file1").into() } else { trn("sp_files", format::group(n as usize)) }
}
fn name(n: &Node) -> String {
    match n.what {
        What::Rest => trn("sp_rest", format::group(n.files as usize)),
        w => {
            // a name runs its own way inside a line that runs the other way
            let raw = n.name.to_string_lossy();
            let way = if pango::find_base_dir(&raw) == pango::Direction::Rtl { '\u{2067}' } else { '\u{2066}' };
            format!("{way}{}\u{2069}", format::name(&raw, w == What::Dir, true))
        }
    }
}
fn ext(n: &Node) -> String {
    if n.what == What::File { format::ext(&n.name.to_string_lossy()) } else { String::new() }
}
/// Rectangles for what is in a folder, and inside the large ones again.
fn lay(n: &Node, r: scan::Rect, way: &mut Vec<usize>, out: &mut Vec<Tile>) {
    const HEAD: f64 = 23.;
    let v: Vec<f64> = n.kids.iter().map(|k| k.size as f64).collect();
    for (i, (k, at)) in n.kids.iter().zip(scan::squares(&v, r)).enumerate() {
        // too small to see or to point at; those that follow are smaller
        if at[2] < 3. || at[3] < 3. {
            continue;
        }
        way.push(i);
        let open = k.what == What::Dir && !k.kids.is_empty() && at[2] > 70. && at[3] > 60. && way.len() < 4;
        out.push(Tile { at, way: way.clone(), name: if open && at[2] > 190. { format!("{}  {}", name(k), format::size(k.size)) } else { name(k) }, size: k.size, what: k.what, kind: format::kind(&ext(k)), open });
        if open {
            lay(k, [at[0] + 4., at[1] + HEAD, at[2] - 8., at[3] - HEAD - 4.], way, out);
        }
        way.pop();
    }
}
