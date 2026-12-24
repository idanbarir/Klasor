//! `klasor --portal`: answers other apps that ask for a file to open or a
//! place to save, through xdg-desktop-portal. It runs as a process of its
//! own, started when it is needed and gone a while later, so that nothing
//! that happens in the main window can hold up a save, nor the other way.

use crate::pick::{self, Answer, Choice, Filter, Kind, Request};
use crate::window::{self, Win};
use crate::{config, APP_ID};
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

const NAME: &str = "org.freedesktop.impl.portal.desktop.klasor";
const XML: &str = r#"<node>
<interface name="org.freedesktop.impl.portal.FileChooser">
<method name="OpenFile"><arg type="o" name="handle" direction="in"/><arg type="s" name="app_id" direction="in"/><arg type="s" name="parent_window" direction="in"/><arg type="s" name="title" direction="in"/><arg type="a{sv}" name="options" direction="in"/><arg type="u" name="response" direction="out"/><arg type="a{sv}" name="results" direction="out"/></method>
<method name="SaveFile"><arg type="o" name="handle" direction="in"/><arg type="s" name="app_id" direction="in"/><arg type="s" name="parent_window" direction="in"/><arg type="s" name="title" direction="in"/><arg type="a{sv}" name="options" direction="in"/><arg type="u" name="response" direction="out"/><arg type="a{sv}" name="results" direction="out"/></method>
<method name="SaveFiles"><arg type="o" name="handle" direction="in"/><arg type="s" name="app_id" direction="in"/><arg type="s" name="parent_window" direction="in"/><arg type="s" name="title" direction="in"/><arg type="a{sv}" name="options" direction="in"/><arg type="u" name="response" direction="out"/><arg type="a{sv}" name="results" direction="out"/></method>
</interface>
<interface name="org.freedesktop.impl.portal.Request"><method name="Close"/></interface>
</node>"#;

/// Counts the seconds in which the window was still answering.
static BEAT: AtomicU64 = AtomicU64::new(0);
/// A window that has not moved for this long is stuck. The process then ends,
/// which the asking app sees as "cancelled", and the next question starts anew.
const STUCK: u64 = 12;

thread_local! {
    static OPEN: RefCell<HashMap<u64, glib::WeakRef<gtk::ApplicationWindow>>> = RefCell::default();
    static TURN: Cell<u64> = const { Cell::new(0) };
    static HOLD: RefCell<Option<gio::ApplicationHoldGuard>> = const { RefCell::new(None) };
}

/// From the bus to the window, and back.
enum Msg {
    Ask { id: u64, method: String, v: glib::Variant },
    Close { id: u64 },
}
type Reply = (u64, glib::Variant);

/// The bus has a thread of its own. The portal waits for this process to
/// appear while GTK, as it starts, asks the portal for the desktop's
/// settings: on one thread, each would wait for the other.
fn bus(tx: async_channel::Sender<Msg>, rx: async_channel::Receiver<Reply>) -> Result<(), glib::Error> {
    let ctx = glib::MainContext::thread_default().unwrap();
    let c = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)?;
    let node = gio::DBusNodeInfo::for_xml(XML)?;
    let chooser = node.lookup_interface("org.freedesktop.impl.portal.FileChooser").unwrap();
    let request = node.lookup_interface("org.freedesktop.impl.portal.Request").unwrap();
    type Waiting = HashMap<u64, (gio::DBusMethodInvocation, Option<gio::RegistrationId>)>;
    let waiting: Rc<RefCell<Waiting>> = Rc::default();
    let (w, next) = (waiting.clone(), Cell::new(0));
    c.register_object("/org/freedesktop/portal/desktop", &chooser)
        .method_call(move |c, _, _, _, method, v, inv| {
            let id = next.get() + 1;
            next.set(id);
            // the app can take its question back
            let t = tx.clone();
            let handle = v.child_value(0).str().unwrap_or("").to_string();
            let reg = c.register_object(&handle, &request).method_call(move |_, _, _, _, _, _, inv| {
                inv.return_value(None);
                let _ = t.send_blocking(Msg::Close { id });
            }).build();
            w.borrow_mut().insert(id, (inv, reg.ok()));
            let _ = tx.send_blocking(Msg::Ask { id, method: method.into(), v });
        })
        .build()?;
    const DO_NOT_QUEUE: u32 = 4;
    let r = c.call_sync(Some("org.freedesktop.DBus"), "/org/freedesktop/DBus", "org.freedesktop.DBus", "RequestName", Some(&(NAME, DO_NOT_QUEUE).to_variant()), None, gio::DBusCallFlags::NONE, 5000, gio::Cancellable::NONE)?;
    if r.child_value(0).get::<u32>() != Some(1) {
        // another one is already there
        std::process::exit(0);
    }
    ctx.spawn_local(async move {
        while let Ok((id, v)) = rx.recv().await {
            let Some((inv, reg)) = waiting.borrow_mut().remove(&id) else { continue };
            if let Some(r) = reg {
                let _ = c.unregister_object(r);
            }
            inv.return_value(Some(&v));
        }
    });
    glib::MainLoop::new(Some(&ctx), false).run();
    Ok(())
}

pub fn main() -> glib::ExitCode {
    let (tx, asks) = async_channel::unbounded();
    let (replies, rx) = async_channel::unbounded();
    std::thread::spawn(move || {
        let r = glib::MainContext::new().with_thread_default(|| bus(tx, rx));
        if let Ok(Err(e)) = r {
            eprintln!("klasor: {e}");
        }
        std::process::exit(1);
    });
    let app = gtk::Application::new(Some(APP_ID), gio::ApplicationFlags::NON_UNIQUE);
    app.connect_startup(|_| window::init(&gdk::Display::default().expect("no display")));
    app.connect_activate(move |app| {
        HOLD.set(Some(app.hold()));
        let (app, asks, replies) = (app.clone(), asks.clone(), replies.clone());
        rest(&app);
        glib::spawn_future_local(async move {
            while let Ok(m) = asks.recv().await {
                match m {
                    Msg::Ask { id, method, v } => call(&app, id, &method, &v, replies.clone()),
                    Msg::Close { id } => {
                        let w = OPEN.with_borrow(|o| o.get(&id).and_then(|w| w.upgrade()));
                        if let Some(w) = w {
                            w.close();
                        }
                    }
                }
            }
        });
    });
    glib::timeout_add_seconds_local(1, || {
        BEAT.fetch_add(1, Ordering::Relaxed);
        glib::ControlFlow::Continue
    });
    std::thread::spawn(|| {
        let (mut last, mut still) = (0, 0);
        loop {
            std::thread::sleep(Duration::from_secs(1));
            let now = BEAT.load(Ordering::Relaxed);
            still = if now == last { still + 1 } else { 0 };
            last = now;
            if still >= STUCK {
                eprintln!("klasor: the file window stopped answering; ending it");
                std::process::exit(1);
            }
        }
    });
    app.run_with_args(&[""; 0])
}
/// Ends the process when nothing was asked for some minutes.
fn rest(app: &gtk::Application) {
    let n = TURN.get() + 1;
    TURN.set(n);
    let app = app.clone();
    glib::timeout_add_seconds_local_once(180, move || {
        if TURN.get() == n && OPEN.with_borrow(|o| o.is_empty()) {
            app.quit();
        }
    });
}

/// Paths come as bytes with a zero at the end.
fn path(d: &glib::VariantDict, k: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let mut b: Vec<u8> = d.lookup(k).ok()??;
    b.truncate(b.iter().position(|x| *x == 0).unwrap_or(b.len()));
    (!b.is_empty()).then(|| std::ffi::OsString::from_vec(b).into())
}
type RawFilter = (String, Vec<(u32, String)>);
fn request(method: &str, title: &str, o: &glib::VariantDict) -> Request {
    let flag = |k: &str| o.lookup::<bool>(k).ok().flatten().unwrap_or(false);
    let text = |k: &str| o.lookup::<String>(k).ok().flatten();
    let mut r = Request::new(
        match method {
            "SaveFile" => Kind::Save,
            "SaveFiles" => {
                use std::os::unix::ffi::OsStringExt;
                let f: Vec<Vec<u8>> = o.lookup("files").ok().flatten().unwrap_or_default();
                Kind::Into(f.into_iter().map(|mut b| { b.retain(|x| *x != 0); std::ffi::OsString::from_vec(b).to_string_lossy().into_owned() }).collect())
            }
            _ => Kind::Open { many: flag("multiple"), dirs: flag("directory") },
        },
        title,
    );
    r.accept = text("accept_label");
    let filter = |f: RawFilter| Filter { name: f.0, rules: f.1 };
    r.filters = o.lookup::<Vec<RawFilter>>("filters").ok().flatten().unwrap_or_default().into_iter().map(filter).collect();
    if let Some(f) = o.lookup::<RawFilter>("current_filter").ok().flatten().map(filter) {
        r.filter = r.filters.iter().position(|x| *x == f).unwrap_or_else(|| {
            r.filters.push(f);
            r.filters.len() - 1
        });
    }
    type RawChoice = (String, String, Vec<(String, String)>, String);
    r.choices = o.lookup::<Vec<RawChoice>>("choices").ok().flatten().unwrap_or_default().into_iter().map(|c| Choice {
        now: if c.3.is_empty() { c.2.first().map_or("false".into(), |o| o.0.clone()) } else { c.3 },
        id: c.0,
        label: c.1,
        options: c.2,
    }).collect();
    r.dir = path(o, "current_folder");
    r.name = text("current_name").unwrap_or_default();
    if let Some(f) = path(o, "current_file") {
        r.dir = f.parent().map(Into::into).or(r.dir);
        if let Some(n) = f.file_name().filter(|_| r.name.is_empty()) {
            r.name = n.to_string_lossy().into_owned();
        }
    }
    r
}
fn reply(r: &Request, a: Option<Answer>) -> glib::Variant {
    let d = glib::VariantDict::new(None);
    let code = match a {
        None => 1u32,
        Some(a) => {
            let u: Vec<String> = a.paths.iter().filter_map(|p| glib::filename_to_uri(p, None).ok()).map(|u| u.into()).collect();
            d.insert("uris", u);
            d.insert("choices", a.choices);
            if let Some(f) = r.filters.get(a.filter) {
                d.insert("current_filter", (f.name.clone(), f.rules.clone()));
            }
            if matches!(r.kind, Kind::Open { .. }) {
                d.insert("writable", true);
            }
            0
        }
    };
    glib::Variant::tuple_from_iter([code.to_variant(), d.end()])
}
fn call(app: &gtk::Application, id: u64, method: &str, v: &glib::Variant, replies: async_channel::Sender<Reply>) {
    let s = |i: usize| v.child_value(i).str().unwrap_or("").to_string();
    let (parent, title) = (s(2), s(3));
    let o = glib::VariantDict::new(Some(&v.child_value(4)));
    // settings may have changed in the main window since the last time
    config::refresh();
    window::restyle();
    let req = request(method, &title, &o);
    let (r2, a2) = (req.clone(), app.clone());
    let w = pick::ask(app, req, move |a| {
        let _ = replies.send_blocking((id, reply(&r2, a)));
        OPEN.with_borrow_mut(|o| o.remove(&id));
        rest(&a2);
    });
    OPEN.with_borrow_mut(|o| o.insert(id, w.window.downgrade()));
    w.window.set_modal(o.lookup::<bool>("modal").ok().flatten().unwrap_or(true));
    attach(&w, &parent);
    w.window.present();
}
/// Keeps the window over the one of the app that asked.
fn attach(w: &Win, parent: &str) {
    WidgetExt::realize(&w.window);
    let Some(s) = w.window.surface() else { return };
    if let Some(h) = parent.strip_prefix("wayland:") {
        if let Some(t) = s.downcast_ref::<gdk4_wayland::WaylandToplevel>() {
            t.set_transient_for_exported(h);
        }
    } else if let Some(x) = parent.strip_prefix("x11:").and_then(|h| u64::from_str_radix(h.trim_start_matches("0x"), 16).ok()) {
        let d = WidgetExt::display(&w.window);
        if let (Some(s), Some(d)) = (s.downcast_ref::<gdk4_x11::X11Surface>(), d.downcast_ref::<gdk4_x11::X11Display>()) {
            // SAFETY: the display and our window are alive; a parent that is
            // gone only makes the X server ignore the hint.
            unsafe { x11::xlib::XSetTransientForHint(d.xdisplay(), s.xid(), x) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn questions_and_answers() {
        let o = glib::VariantDict::new(None);
        o.insert("current_name", "דוח.pdf");
        o.insert("current_folder", b"/tmp\0".to_vec());
        o.insert("filters", vec![("PDF".to_string(), vec![(0u32, "*.pdf".to_string())])]);
        o.insert("current_filter", ("All".to_string(), vec![(0u32, "*".to_string())]));
        let r = request("SaveFile", "t", &o);
        assert_eq!((r.kind.clone(), r.name.as_str(), r.dir.clone(), r.filters.len(), r.filter), (Kind::Save, "דוח.pdf", Some("/tmp".into()), 2, 1));
        let v = reply(&r, Some(Answer { paths: vec!["/tmp/א ב.pdf".into()], filter: 0, choices: vec![] }));
        assert_eq!(v.type_().as_str(), "(ua{sv})");
        let d = glib::VariantDict::new(Some(&v.child_value(1)));
        assert_eq!(d.lookup::<Vec<String>>("uris").unwrap().unwrap(), ["file:///tmp/%D7%90%20%D7%91.pdf"]);
        assert_eq!(reply(&r, None).child_value(0).get::<u32>(), Some(1));
        let o = glib::VariantDict::new(None);
        o.insert("multiple", true);
        assert_eq!(request("OpenFile", "", &o).kind, Kind::Open { many: true, dirs: false });
    }
}
