//! Quick look: the marked file, large, without opening an app. The arrows go
//! on to the next file; Space or Escape closes.

use crate::doc::{self, Align, Para};
use crate::files::Entry;
use crate::i18n::{count, rtl, tr, trn};
use crate::icons::FileIcon;
use crate::sheet::Sheet;
use crate::shot::{self, Line};
use crate::ui::*;
use crate::window::Win;
use crate::{config, dialogs, facts, format, pack, pdf, sheet, thumbs};
use gtk::prelude::*;
use gtk::{gdk, glib, pango};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

struct Look {
    w: Rc<Win>,
    window: gtk::Window,
    title: gtk::Label,
    count: gtk::Label,
    stage: gtk::Overlay,
    page: gtk::Label,
    /// The marked files, if there were several; otherwise all of the folder.
    some: Vec<Entry>,
    /// What was searched for inside files, to be marked in the text.
    terms: crate::find::Terms,
    at: Cell<u32>,
    entry: RefCell<Entry>,
    work: RefCell<Vec<glib::JoinHandle<()>>>,
    stop: RefCell<Arc<AtomicBool>>,
    scroll: RefCell<Option<gtk::ScrolledWindow>>,
    /// What plays now.
    media: RefCell<Option<gtk::MediaFile>>,
    /// Goes to the next sheet or back.
    turn: RefCell<Option<Box<dyn Fn(i32)>>>,
}
enum Found {
    Text(String, bool, bool),
    Doc(Vec<Para>, bool),
    Pdf(Vec<(f64, f64)>, bool),
    Sheets(Vec<Sheet>),
    /// What is in an archive, and in which order, with the depth of each.
    Pack(Arc<Vec<pack::Item>>, Vec<(usize, usize)>),
    Note(&'static str),
}

/// Is there something to look at?
pub fn open(w: &Rc<Win>) -> bool {
    let s = w.tab().selected();
    let Some(e) = s.first().cloned() else { return false };
    let at = if s.len() > 1 { 0 } else { (0..w.tab().len()).find(|i| w.tab().item(*i).is_some_and(|x| x.path == e.path)).unwrap_or(0) };
    let window = css(gtk::Window::new(), "klasor");
    window.set_transient_for(Some(&w.window));
    window.set_modal(true);
    let (ww, wh) = (w.window.width().max(640), w.window.height().max(480));
    window.set_default_size((ww * 9 / 10).min(960), (wh * 19 / 20).min(1200));
    window.set_direction(w.window.direction());
    let h = gtk::HeaderBar::new();
    let title = css(name_label(""), "title");
    title.set_ellipsize(pango::EllipsizeMode::Middle);
    let count = css(gtk::Label::new(None), "dim small");
    let t = vbox(0);
    t.set_valign(gtk::Align::Center);
    title.set_halign(gtk::Align::Center);
    t.append(&title);
    t.append(&count);
    h.set_title_widget(Some(&t));
    window.set_titlebar(Some(&h));
    let stage = css(gtk::Overlay::new(), "look");
    let page = css(gtk::Label::new(None), "counter");
    page.set_halign(gtk::Align::Center);
    page.set_valign(gtk::Align::End);
    page.set_margin_bottom(14);
    page.set_can_target(false);
    page.set_visible(false);
    stage.add_overlay(&page);
    window.set_child(Some(&stage));
    let l = Rc::new(Look {
        w: w.clone(),
        window: window.clone(),
        title,
        count,
        stage,
        page,
        some: if s.len() > 1 { s } else { vec![] },
        terms: if w.tab().inside() { crate::find::Terms::new(&w.tab().query.borrow()) } else { Default::default() },
        at: Cell::new(at),
        entry: RefCell::new(e),
        work: RefCell::default(),
        stop: RefCell::default(),
        scroll: RefCell::default(),
        media: RefCell::default(),
        turn: RefCell::default(),
    });
    let go = |d: i32| {
        let l = Rc::downgrade(&l);
        move || if let Some(l) = l.upgrade() { l.step(d) }
    };
    let (p, n) = if rtl() { ("fwd", "back") } else { ("back", "fwd") };
    if l.len() > 1 {
        h.pack_start(&button(p, None, tr("look_prev"), go(-1)));
        h.pack_start(&button(n, None, tr("look_next"), go(1)));
    }
    let l2 = Rc::downgrade(&l);
    h.pack_end(&button("open", Some(tr("open")), "Enter", move || if let Some(l) = l2.upgrade() { l.launch() }));
    // the window's handlers keep `l` alive for as long as the window lives
    let k = gtk::EventControllerKey::new();
    k.set_propagation_phase(gtk::PropagationPhase::Capture);
    let l2 = l.clone();
    k.connect_key_pressed(move |_, key, _, m| if l2.key(key, m) { glib::Propagation::Stop } else { glib::Propagation::Proceed });
    window.add_controller(k);
    let l2 = l.clone();
    window.connect_close_request(move |_| {
        l2.drop_work();
        l2.w.tab().focus();
        glib::Propagation::Proceed
    });
    l.show();
    window.present();
    gtk::prelude::GtkWindowExt::set_focus(&window, None::<&gtk::Widget>);
    true
}

impl Look {
    fn len(&self) -> u32 {
        if self.some.is_empty() { self.w.tab().len() } else { self.some.len() as u32 }
    }
    fn step(self: &Rc<Self>, d: i32) {
        let n = self.at.get() as i64 + d as i64;
        if n < 0 || n >= self.len() as i64 {
            return;
        }
        let i = n as u32;
        let e = if self.some.is_empty() { self.w.tab().item(i) } else { self.some.get(i as usize).cloned() };
        let Some(e) = e else { return };
        self.at.set(i);
        if self.some.is_empty() {
            self.w.tab().go_to(i);
        }
        self.entry.replace(e);
        self.show();
    }
    fn launch(&self) {
        let (w, e) = (self.w.clone(), self.entry.borrow().clone());
        self.window.close();
        glib::idle_add_local_once(move || w.open_entry(&e));
    }
    fn key(self: &Rc<Self>, key: gdk::Key, m: gdk::ModifierType) -> bool {
        use gdk::Key as K;
        let (ctrl, shift) = (m.contains(gdk::ModifierType::CONTROL_MASK), m.contains(gdk::ModifierType::SHIFT_MASK));
        if let Some(f) = self.media.borrow().as_ref() {
            match key {
                K::space if ctrl => {
                    f.set_playing(!f.is_playing());
                    return true;
                }
                // time goes to the right in every language, as on the slider
                K::Left | K::Right if shift => {
                    let to = f.timestamp() + if key == K::Right { 10_000_000 } else { -10_000_000 };
                    f.seek(to.clamp(0, f.duration().max(0)));
                    return true;
                }
                _ => {}
            }
        }
        if ctrl && matches!(key, K::Page_Down | K::Page_Up) {
            if let Some(t) = self.turn.borrow().as_ref() {
                t(if key == K::Page_Down { 1 } else { -1 });
            }
            return true;
        }
        if m.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK) {
            return false;
        }
        let on = if rtl() { -1 } else { 1 };
        match key {
            K::space | K::Escape => self.window.close(),
            K::Return | K::KP_Enter => self.launch(),
            K::Down => self.step(1),
            K::Up => self.step(-1),
            K::Right => self.step(on),
            K::Left => self.step(-on),
            K::Page_Down | K::Page_Up | K::Home | K::End => {
                let Some(s) = self.scroll.borrow().clone() else { return true };
                let a = s.vadjustment();
                a.set_value(match key {
                    K::Page_Down => a.value() + a.page_size() * 0.9,
                    K::Page_Up => a.value() - a.page_size() * 0.9,
                    K::Home => 0.,
                    _ => a.upper(),
                });
            }
            _ => return false,
        }
        true
    }
    fn drop_work(&self) {
        self.stop.borrow().store(true, Ordering::Relaxed);
        self.work.take().into_iter().for_each(|h| h.abort());
        self.turn.take();
        if let Some(f) = self.media.take() {
            f.pause();
            f.clear();
        }
    }
    fn spawn(&self, f: impl std::future::Future<Output = ()> + 'static) {
        self.work.borrow_mut().push(glib::spawn_future_local(f));
    }
    fn put(&self, c: &impl IsA<gtk::Widget>, scroll: Option<&gtk::ScrolledWindow>) {
        self.stage.set_child(Some(c));
        self.scroll.replace(scroll.cloned());
    }

    fn show(self: &Rc<Self>) {
        self.drop_work();
        self.page.set_visible(false);
        let e = self.entry.borrow().clone();
        self.title.set_text(&format::isolate(&e.name));
        self.window.set_title(Some(&e.name));
        let n = self.len();
        self.count.set_visible(n > 1);
        self.count.set_text(&format::ltr(&format!("{} / {n}", self.at.get() + 1)));
        let kind = format::kind(&e.ext()).key;
        // files inside an archive are not on the drive
        if e.is_dir || e.path.parent().is_some_and(|p| crate::pack::split(p).is_some()) {
            return self.card(&e, "");
        }
        if e.size == 0 {
            return self.card(&e, "look_empty");
        }
        if matches!(kind, "k_audio" | "k_video") {
            return self.play(&e, kind == "k_video");
        }
        let l = Rc::downgrade(self);
        // what was there stays until the new one is ready, unless that takes long
        self.spawn(async move {
            glib::timeout_future(std::time::Duration::from_millis(350)).await;
            if let Some(l) = l.upgrade() {
                let s = gtk::Spinner::new();
                s.set_size_request(36, 36);
                s.set_halign(gtk::Align::Center);
                s.set_valign(gtk::Align::Center);
                s.start();
                l.put(&s, None);
            }
        });
        let l = Rc::downgrade(self);
        self.spawn(async move {
            if kind == "k_image" {
                let t = match thumbs::large(&e).await {
                    None => thumbs::get(&e, 1024).await,
                    t => t,
                };
                let e2 = e.clone();
                let more = match config::get(|c| c.look_facts) {
                    true => crate::pool::run(move || shot::read(&e2)).await.unwrap_or_default(),
                    _ => vec![],
                };
                let Some(l) = l.upgrade() else { return };
                l.ready();
                return match t {
                    Some(t) => l.picture(&t, &more),
                    None => l.card(&e, "look_none"),
                };
            }
            let e2 = e.clone();
            // a large archive is read through; no longer than it is looked at
            let stop: crate::files::Stop = Arc::new(AtomicBool::new(false));
            if let Some(l) = l.upgrade() {
                l.stop.replace(stop.clone());
            }
            let f = crate::pool::run(move || find(&e2, kind, &stop)).await;
            let Some(l) = l.upgrade() else { return };
            l.ready();
            match f {
                Some(Found::Text(s, mono, more)) => l.text(more, mono, |b| b.set_text(&s)),
                Some(Found::Doc(v, more)) => l.text(more, false, |b| fill(b, &v)),
                Some(Found::Pdf(v, more)) => l.pdf(&e, v, more),
                Some(Found::Sheets(v)) => l.sheets(v),
                Some(Found::Pack(v, order)) => l.pack(v, order),
                Some(Found::Note(n)) => l.card(&e, n),
                None => l.card(&e, "look_none"),
            }
        });
    }
    fn terms(&self) -> crate::find::Terms {
        self.terms.as_found(self.entry.borrow().near)
    }
    /// The content is here: the spinner that waits is not needed.
    fn ready(&self) {
        if let Some(h) = self.work.borrow().first() {
            h.abort();
        }
    }
    /// Nothing to draw: the icon and what is known.
    fn card(&self, e: &Entry, note: &str) {
        self.put(&self.about(e, note), None);
    }
    fn about(&self, e: &Entry, note: &str) -> gtk::Box {
        let b = css(vbox(0), "card");
        b.set_size_request(380, -1);
        b.set_halign(gtk::Align::Center);
        b.set_valign(gtk::Align::Center);
        self.stop.replace(dialogs::describe_entry(&b, e, true, self.window.scale_factor()));
        if !note.is_empty() {
            let l = css(wrap_label(tr(note)), "dim");
            l.set_margin_top(12);
            b.append(&l);
        }
        b
    }
    /// Sound and film.
    fn play(self: &Rc<Self>, e: &Entry, film: bool) {
        let f = gtk::MediaFile::for_filename(&e.path);
        let bar = gtk::MediaControls::new(Some(&f));
        // time goes to the right in every language
        every(bar.upcast_ref(), &|w| w.set_direction(gtk::TextDirection::Ltr));
        if film {
            // done here, since the player does not
            let p = match matches!(e.ext().as_str(), "mp4" | "m4v" | "mov").then(|| facts::turn(&e.path)).unwrap_or(0) {
                0 => gtk::Picture::for_paintable(&f),
                n => gtk::Picture::for_paintable(&turned::Turned::new(f.upcast_ref(), n)),
            };
            p.set_vexpand(true);
            p.set_hexpand(true);
            let g = gtk::GestureClick::new();
            let f2 = f.downgrade();
            g.connect_released(move |_, _, _, _| if let Some(f) = f2.upgrade() { f.set_playing(!f.is_playing()) });
            p.add_controller(g);
            let all = vbox(0);
            all.append(&p);
            all.append(&css(bar, "lookfoot"));
            self.put(&all, None);
        } else {
            let b = self.about(e, "");
            bar.set_margin_top(14);
            b.append(&bar);
            self.put(&b, None);
        }
        // a missing decoder shows only now
        let (l, e) = (Rc::downgrade(self), e.clone());
        let failed = move || {
            let l = l.clone();
            let e = e.clone();
            glib::idle_add_local_once(move || if let Some(l) = l.upgrade().filter(|l| l.entry.borrow().path == e.path) {
                l.media.take();
                l.card(&e, "look_play");
            });
        };
        if f.error().is_some() {
            return failed();
        }
        f.connect_error_notify(move |f| if f.error().is_some() { failed() });
        if config::get(|c| c.look_play) {
            f.play();
        }
        self.media.replace(Some(f));
    }
    /// The names in an archive, as a tree.
    fn pack(&self, v: Arc<Vec<pack::Item>>, order: Vec<(usize, usize)>) {
        let files = || order.iter().map(|x| &v[x.0]).filter(|i| i.what != pack::What::Dir);
        let mut sum = vec![count("pack_file1", "pack_files", files().count()), format::size(files().map(|i| i.size).sum())];
        if files().any(|i| i.locked) {
            sum.push(tr("look_pack_lock").into());
        }
        let rows = gtk::StringList::new(&[]);
        // the text is not used: a row is its number
        rows.splice(0, 0, &vec![""; order.len()]);
        let f = gtk::SignalListItemFactory::new();
        f.connect_setup(|_, o| {
            let h = css(hbox(10), "packrow");
            h.append(&FileIcon::new(22));
            let n = name_label("");
            n.set_hexpand(true);
            h.append(&n);
            h.append(&css(label(""), "dim small"));
            o.downcast_ref::<gtk::ListItem>().unwrap().set_child(Some(&h));
        });
        f.connect_bind(move |_, o| {
            let li = o.downcast_ref::<gtk::ListItem>().unwrap();
            let Some((i, deep)) = order.get(li.position() as usize) else { return };
            let i = &v[*i];
            let dir = i.what == pack::What::Dir;
            let name = i.path.file_name().unwrap_or_default().to_string_lossy();
            let h = li.child().unwrap();
            let ic = h.first_child().and_downcast::<FileIcon>().unwrap();
            // names stay in sight, however deep
            ic.set_margin_start(24 * (*deep).min(12) as i32);
            if dir { ic.set_dir() } else { ic.set_file(&format::ext(&name), None) }
            let n = ic.next_sibling().and_downcast::<gtk::Label>().unwrap();
            n.set_text(&format::name(&name, dir, true));
            n.set_tooltip_text(Some(&i.path.to_string_lossy()));
            h.last_child().and_downcast::<gtk::Label>().unwrap().set_text(&if dir { String::new() } else { format::size(i.size) });
            li.set_accessible_label(&name);
        });
        let list = css(gtk::ListView::new(Some(gtk::NoSelection::new(Some(rows))), Some(f)), "packlist");
        describe(&list, tr("look_pack"));
        let s = gtk::ScrolledWindow::new();
        s.set_hscrollbar_policy(gtk::PolicyType::Never);
        s.set_vexpand(true);
        s.set_child(Some(&list));
        let all = vbox(0);
        all.append(&s);
        all.append(&css(gtk::Label::new(Some(&sum.join("   ·   "))), "lookfoot"));
        self.put(&all, Some(&s));
    }
    fn sheets(self: &Rc<Self>, v: Vec<Sheet>) {
        let all = vbox(0);
        let place = vbox(0);
        place.set_vexpand(true);
        all.append(&place);
        let more = self.more();
        all.append(&more);
        let bar = hbox(6);
        let v = Rc::new(v);
        let now = Rc::new(Cell::new(usize::MAX));
        let tabs: Rc<Vec<gtk::Button>> = Rc::new(v.iter().map(|s| {
            let b = css(gtk::Button::with_label(&format::isolate(&s.name)), "seg");
            b.set_focusable(false);
            bar.append(&b);
            b
        }).collect());
        let go: Rc<dyn Fn(usize)> = {
            let (l, v, tabs, now, place) = (Rc::downgrade(self), v.clone(), tabs.clone(), now.clone(), place.downgrade());
            Rc::new(move |i| {
                let (Some(l), Some(place)) = (l.upgrade(), place.upgrade()) else { return };
                if now.replace(i) == i {
                    return;
                }
                clear(&place);
                let s = l.table(&v[i]);
                place.append(&s);
                l.scroll.replace(s.downcast().ok());
                more.set_visible(v[i].more);
                for (k, b) in tabs.iter().enumerate() {
                    if k == i { b.add_css_class("on") } else { b.remove_css_class("on") }
                }
            })
        };
        for (i, b) in tabs.iter().enumerate() {
            let go = go.clone();
            b.connect_clicked(move |_| go(i));
        }
        if v.len() > 1 {
            let s = css(gtk::ScrolledWindow::new(), "lookfoot");
            s.set_vscrollbar_policy(gtk::PolicyType::Never);
            s.set_child(Some(&bar));
            all.append(&s);
        }
        self.put(&all, None);
        // to the sheet where the words were found
        let first = (!self.terms.none()).then(|| v.iter().position(|s| crate::grid::Content::hit(s, &self.terms()).is_some())).flatten();
        go(first.unwrap_or(0));
        let n = v.len() as i32;
        self.turn.replace(Some(Box::new(move |d| go((now.get() as i32 + d).clamp(0, n - 1) as usize))));
    }
    fn table(&self, s: &Sheet) -> gtk::Widget {
        if s.rows.is_empty() {
            let l = css(gtk::Label::new(Some(tr("look_blank"))), "dim");
            l.set_vexpand(true);
            return l.upcast();
        }
        let p = crate::grid::show(s, &self.terms());
        if let Some(g) = p.child() {
            describe(&g, tr("look_table"));
        }
        p.upcast()
    }
    fn picture(&self, t: &gdk::Texture, more: &[Line]) {
        let p = gtk::Picture::for_paintable(t);
        p.set_content_fit(gtk::ContentFit::ScaleDown);
        p.set_can_shrink(true);
        for f in [gtk::Picture::set_margin_top, gtk::Picture::set_margin_bottom, gtk::Picture::set_margin_start, gtk::Picture::set_margin_end] {
            f(&p, 14);
        }
        p.set_hexpand(true);
        p.set_vexpand(true);
        let style = config::get(|c| c.date.clone());
        // the rest is in the info panel
        let v: Vec<String> = more.iter().filter_map(|l| match l {
            Line::Taken(t) => Some(format::date(*t, &style, true)),
            Line::Text("ph_camera" | "ph_how", s) => Some(s.clone()),
            _ => None,
        }).collect();
        if v.is_empty() {
            return self.put(&p, None);
        }
        let l = css(gtk::Label::new(Some(&v.join("   ·   "))), "lookfoot");
        l.set_ellipsize(pango::EllipsizeMode::End);
        l.set_selectable(true);
        l.set_focusable(false);
        let all = vbox(0);
        all.append(&p);
        all.append(&l);
        self.put(&all, None);
    }
    fn text(&self, more: bool, mono: bool, put: impl FnOnce(&gtk::TextBuffer)) {
        let v = gtk::TextView::new();
        v.set_editable(false);
        v.set_cursor_visible(false);
        v.set_monospace(mono);
        v.set_wrap_mode(gtk::WrapMode::WordChar);
        v.set_top_margin(30);
        v.set_bottom_margin(40);
        v.set_pixels_below_lines(if mono { 1 } else { 5 });
        v.set_pixels_inside_wrap(if mono { 1 } else { 4 });
        put(&v.buffer());
        let b = v.buffer();
        b.place_cursor(&b.start_iter());
        if !self.terms.none() {
            let spans = self.terms().spans(&b.text(&b.start_iter(), &b.end_iter(), true));
            let t = gtk::TextTag::new(None);
            let (back, ink) = if crate::theme::dark() { ("#6b5510", "#ffffff") } else { ("#ffe38a", "#1c1c1c") };
            t.set_background(Some(back));
            t.set_foreground(Some(ink));
            b.tag_table().add(&t);
            for (x, y) in &spans {
                b.apply_tag(&t, &b.iter_at_offset(*x as i32), &b.iter_at_offset(*y as i32));
            }
            if let Some((x, _)) = spans.first() {
                let m = b.create_mark(None, &b.iter_at_offset(*x as i32), true);
                let v = v.downgrade();
                // once the lines have their places
                glib::timeout_add_local_once(std::time::Duration::from_millis(150), move || if let Some(v) = v.upgrade() {
                    v.scroll_to_mark(&m, 0., true, 0., 0.3);
                });
            }
        }
        let s = gtk::ScrolledWindow::new();
        s.set_child(Some(&v));
        s.set_vexpand(true);
        // lines of a length that is good to read, in the middle
        let v2 = v.downgrade();
        let wide = if mono { 980. } else { 740. };
        s.hadjustment().connect_page_size_notify(move |a| {
            let (Some(v), m) = (v2.upgrade(), ((a.page_size() - wide) / 2.).max(28.) as i32) else { return };
            if v.left_margin() != m {
                glib::idle_add_local_once(move || {
                    v.set_left_margin(m);
                    v.set_right_margin(m);
                });
            }
        });
        let all = vbox(0);
        all.append(&s);
        if more {
            all.append(&self.more());
        }
        self.put(&all, Some(&s));
    }
    fn more(&self) -> gtk::Label {
        let l = css(gtk::Label::new(Some(tr("look_more"))), "dim small");
        l.set_halign(gtk::Align::Center);
        l.set_wrap(true);
        l.set_margin_top(8);
        l.set_margin_bottom(8);
        l
    }
    fn pdf(self: &Rc<Self>, e: &Entry, sizes: Vec<(f64, f64)>, more: bool) {
        let col = vbox(16);
        col.set_margin_top(16);
        col.set_margin_bottom(16);
        // a page holds its place before it is drawn
        let empty = |s: (f64, f64)| gdk::Paintable::new_empty((s.0 * 2.) as i32, (s.1 * 2.) as i32);
        let pages: Vec<gtk::Picture> = sizes
            .iter()
            .map(|s| {
                let p = css(gtk::Picture::for_paintable(&empty(*s)), "page");
                p.set_can_shrink(true);
                col.append(&p);
                p
            })
            .collect();
        if more {
            col.append(&self.more());
        }
        let port = gtk::Viewport::new(None::<&gtk::Adjustment>, None::<&gtk::Adjustment>);
        port.set_vscroll_policy(gtk::ScrollablePolicy::Natural);
        port.set_child(Some(&col));
        port.set_scroll_to_focus(false);
        let s = gtk::ScrolledWindow::new();
        s.set_hscrollbar_policy(gtk::PolicyType::Never);
        s.set_child(Some(&port));
        self.put(&s, Some(&s));

        let n = pages.len();
        // the width each page was drawn at; 0 is not drawn
        let drawn: Rc<RefCell<Vec<i32>>> = Rc::new(RefCell::new(vec![0; n]));
        let (l, e, col2) = (Rc::downgrade(self), e.clone(), col.downgrade());
        // to the page where the words were found
        let to = Cell::new(e.hit.as_ref().map_or(0, |h| h.page as usize).min(n));
        let update = Rc::new(move |a: &gtk::Adjustment| {
            let (Some(l), Some(col)) = (l.upgrade(), col2.upgrade()) else { return };
            let (top, high) = (a.value(), a.page_size());
            if high < 2. || col.width() < 2 {
                return;
            }
            if to.get() > 0 {
                if let Some(r) = pages[to.get() - 1].compute_bounds(&col).filter(|_| a.upper() > high) {
                    to.set(0);
                    // comes back here with the new place
                    return a.set_value(r.y() as f64);
                }
            }
            let mut now = 0;
            let scale = l.window.scale_factor();
            for (i, p) in pages.iter().enumerate() {
                let Some(r) = p.compute_bounds(&col) else { continue };
                // the column's own margin is not part of its bounds
                let (y, h) = (r.y() as f64 + 16., r.height() as f64);
                if y < top + high / 2. {
                    now = i;
                }
                let near = y + h > top - high && y < top + high * 2.;
                let want = (p.width() * scale).clamp(200, 2600);
                let have = drawn.borrow()[i];
                if near && (have == 0 || want as f64 > have as f64 * 1.15) {
                    drawn.borrow_mut()[i] = want;
                    let (path, size, p) = (e.path.clone(), sizes[i], p.downgrade());
                    let d = drawn.clone();
                    l.spawn(async move {
                        let t = crate::pool::run(move || pdf::draw(&path, i + 1, size, want)).await.flatten();
                        // it may have been scrolled away meanwhile
                        if let (Some(t), Some(p), true) = (t, p.upgrade(), d.borrow()[i] == want) {
                            p.set_paintable(Some(&pdf::texture(t)));
                        }
                    });
                } else if have != 0 && (y + h < top - high * 6. || y > top + high * 7.) {
                    drawn.borrow_mut()[i] = 0;
                    p.set_paintable(Some(&empty(sizes[i])));
                }
            }
            l.page.set_visible(n > 1);
            l.page.set_text(&trn("page_of", format::ltr(&format!("{} / {n}", now + 1))));
        });
        // wide windows do not make the pages wider than is comfortable
        let c = col.downgrade();
        s.hadjustment().connect_page_size_notify(move |a| {
            let (Some(c), m) = (c.upgrade(), ((a.page_size() - 1000.) / 2.).max(20.) as i32) else { return };
            if c.margin_start() != m {
                glib::idle_add_local_once(move || {
                    c.set_margin_start(m);
                    c.set_margin_end(m);
                });
            }
        });
        let a = s.vadjustment();
        let u = update.clone();
        a.connect_value_changed(move |a| u(a));
        // sizes change in the middle of layout; look once it is over
        let wait = Rc::new(Cell::new(false));
        a.connect_changed(move |a| {
            if !wait.replace(true) {
                let (a, u, wait) = (a.clone(), update.clone(), wait.clone());
                glib::timeout_add_local_once(std::time::Duration::from_millis(30), move || {
                    wait.set(false);
                    u(&a);
                });
            }
        });
    }
}

/// A film that is shown turned.
mod turned {
    use gtk::subclass::prelude::*;
    use gtk::{gdk, glib, graphene, prelude::*};
    use std::cell::{Cell, OnceCell};

    #[derive(Default)]
    pub struct Inner {
        of: OnceCell<gdk::Paintable>,
        quarters: Cell<u8>,
    }
    #[glib::object_subclass]
    impl ObjectSubclass for Inner {
        const NAME: &'static str = "KlasorTurned";
        type Type = Turned;
        type Interfaces = (gdk::Paintable,);
    }
    impl ObjectImpl for Inner {}
    impl Inner {
        fn side(&self) -> bool {
            self.quarters.get() % 2 == 1
        }
    }
    impl PaintableImpl for Inner {
        fn intrinsic_width(&self) -> i32 {
            self.of.get().map_or(0, |p| if self.side() { p.intrinsic_height() } else { p.intrinsic_width() })
        }
        fn intrinsic_height(&self) -> i32 {
            self.of.get().map_or(0, |p| if self.side() { p.intrinsic_width() } else { p.intrinsic_height() })
        }
        fn intrinsic_aspect_ratio(&self) -> f64 {
            let r = self.of.get().map_or(0., |p| p.intrinsic_aspect_ratio());
            if self.side() && r > 0. { 1. / r } else { r }
        }
        fn snapshot(&self, s: &gdk::Snapshot, w: f64, h: f64) {
            let (Some(p), Some(s)) = (self.of.get(), s.downcast_ref::<gtk::Snapshot>()) else { return };
            let (a, b) = if self.side() { (h, w) } else { (w, h) };
            s.save();
            s.translate(&graphene::Point::new(w as f32 / 2., h as f32 / 2.));
            s.rotate(self.quarters.get() as f32 * 90.);
            s.translate(&graphene::Point::new(-a as f32 / 2., -b as f32 / 2.));
            p.snapshot(s, a, b);
            s.restore();
        }
    }
    glib::wrapper! {
        pub struct Turned(ObjectSubclass<Inner>) @implements gdk::Paintable;
    }
    impl Turned {
        pub fn new(of: &gdk::Paintable, quarters: u8) -> Self {
            let t: Self = glib::Object::new();
            t.imp().quarters.set(quarters);
            let (a, b) = (t.downgrade(), t.downgrade());
            of.connect_invalidate_contents(move |_| if let Some(t) = a.upgrade() { t.invalidate_contents() });
            of.connect_invalidate_size(move |_| if let Some(t) = b.upgrade() { t.invalidate_size() });
            let _ = t.imp().of.set(of.clone());
            t
        }
    }
}
fn every(w: &gtk::Widget, f: &dyn Fn(&gtk::Widget)) {
    f(w);
    let mut k = w.first_child();
    while let Some(x) = k {
        every(&x, f);
        k = x.next_sibling();
    }
}
/// Reads the file; runs aside.
fn find(e: &Entry, kind: &str, stop: &AtomicBool) -> Found {
    let ext = e.ext();
    match ext.as_str() {
        "pdf" => return pdf::pages(&e.path).map_or(Found::Note("look_locked"), |(v, m)| Found::Pdf(v, m)),
        "docx" | "docm" | "dotx" | "odt" | "ott" => return doc::read(&e.path, &ext).map_or(Found::Note("look_locked"), |(v, m)| Found::Doc(v, m)),
        "xlsx" | "xlsm" | "ods" => return sheet::read(&e.path, &ext).map_or(Found::Note("look_locked"), Found::Sheets),
        "csv" | "tsv" => {
            // one column is easier to read as text
            if let Some(v) = sheet::read(&e.path, &ext).filter(|v| v[0].wide() > 1) {
                return Found::Sheets(v);
            }
        }
        _ => {}
    }
    if pack::is_archive(&e.name) {
        return match pack::list(&e.path, stop) {
            Ok(v) if v.is_empty() => Found::Note("look_pack_empty"),
            Ok(v) => {
                let t = pack::tree(&v);
                Found::Pack(v, t)
            }
            Err(crate::ops::Fault::Password | crate::ops::Fault::Locked) => Found::Note("look_pack_locked"),
            Err(_) => Found::Note("f_archive"),
        };
    }
    let known = matches!(kind, "k_text" | "k_code" | "k_web");
    // a file of an unknown kind may still be text
    if known || (kind == "k_file" || ext == "desktop") && e.size < 4 << 20 {
        if let Some((s, more)) = doc::plain(&e.path, doc::MAX_TEXT) {
            return Found::Text(s, !(kind == "k_text" && !matches!(ext.as_str(), "csv" | "tsv" | "log" | "conf" | "ini" | "cfg")), more);
        }
    }
    Found::Note("look_none")
}
fn fill(b: &gtk::TextBuffer, v: &[Para]) {
    let tag = |n: &str, set: &dyn Fn(&gtk::TextTag)| {
        let t = gtk::TextTag::new(Some(n));
        set(&t);
        b.tag_table().add(&t);
    };
    for (i, z) in [1.7, 1.4, 1.2, 1.1, 1.05, 1.].into_iter().enumerate() {
        tag(&format!("h{}", i + 1), &|t| {
            t.set_scale(z);
            t.set_weight(700);
            t.set_pixels_above_lines(14);
        });
    }
    tag("bold", &|t| t.set_weight(700));
    tag("italic", &|t| t.set_style(pango::Style::Italic));
    tag("under", &|t| t.set_underline(pango::Underline::Single));
    tag("strike", &|t| t.set_strikethrough(true));
    tag("note", &|t| {
        t.set_rise(5 * pango::SCALE);
        t.set_scale(0.72);
    });
    tag("center", &|t| t.set_justification(gtk::Justification::Center));
    tag("end", &|t| t.set_justification(gtk::Justification::Right));
    let mut it = b.end_iter();
    for p in v {
        let from = it.offset();
        for (s, l) in &p.runs {
            let tags: Vec<&str> = [(l.bold, "bold"), (l.italic, "italic"), (l.under, "under"), (l.strike, "strike"), (l.note, "note")].into_iter().filter(|x| x.0).map(|x| x.1).collect();
            b.insert_with_tags_by_name(&mut it, s, &tags);
        }
        if p.indent > 1 {
            // deeper lists step in on the side where the line begins
            let mut s = b.iter_at_offset(from);
            b.insert(&mut s, &"\u{2003}".repeat((p.indent as usize - 1).min(8)));
            it = b.end_iter();
        }
        b.insert(&mut it, "\n");
        let s = b.iter_at_offset(from);
        if p.head > 0 {
            b.apply_tag_by_name(&format!("h{}", p.head), &s, &it);
        }
        match p.align {
            Align::Center => b.apply_tag_by_name("center", &s, &it),
            Align::End => b.apply_tag_by_name("end", &s, &it),
            Align::Start => {}
        }
    }
}
