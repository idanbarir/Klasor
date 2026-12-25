//! Servers and drives: connecting to them, keeping them in the sidebar, and
//! letting go of them. The protocols are the desktop's own (GVfs), which also
//! shows a server's files as a folder; so everything else in Klasor works on
//! them as on any other folder. Passwords go to the system's keyring, and only
//! if the user asks for that.

use crate::config::{self, Server};
use crate::i18n::{tr, trn};
use crate::system::{self, Mount};
use crate::ui::*;
use crate::window::Win;
use crate::{format, work};
use gtk::prelude::*;
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// Scheme, and what it is called in the window.
pub const KINDS: &[(&str, &str)] = &[("smb", "sv_smb"), ("davs", "sv_dav"), ("sftp", "sv_sftp"), ("ftp", "sv_ftp")];

/// The address a person meant: "nas", "nas/photos", "\\nas\photos",
/// "https://cloud.example/dav" and full addresses all work. `kind` is used
/// where the text does not say.
pub fn address(text: &str, kind: &str, user: &str) -> Option<String> {
    let text = text.trim().replace('\\', "/");
    let (scheme, rest) = match text.split_once("://") {
        Some((s, r)) => (
            match s.to_lowercase().as_str() {
                "smb" | "cifs" => "smb",
                "sftp" | "ssh" => "sftp",
                "ftp" => "ftp",
                "ftps" => "ftps",
                "http" | "dav" | "webdav" => "dav",
                "https" | "davs" | "webdavs" => "davs",
                _ => return None,
            },
            r.to_string(),
        ),
        None => (kind, text.trim_start_matches('/').to_string()),
    };
    let (host, path) = rest.split_once('/').unwrap_or((&rest, ""));
    let (own, host) = host.rsplit_once('@').map_or((None, host), |(u, h)| (Some(u), h));
    // a password typed into the address would be saved with it
    let own = own.map(|u| u.split(':').next().unwrap_or(u).to_string());
    if host.is_empty() || host.contains(|c: char| c.is_whitespace() || c == '%') {
        return None;
    }
    let esc = |s: &str, keep: &str| glib::Uri::escape_string(s, Some(keep), false).to_string();
    // the names of a site are not part of who the user is there
    let user = own.or_else(|| Some(user.trim()).filter(|u| !u.is_empty() && !scheme.starts_with("dav")).map(|u| esc(&u.replace(['\\', '/'], ";"), ";")));
    let at = user.filter(|u| !u.is_empty()).map(|u| format!("{u}@")).unwrap_or_default();
    // "%20" stays, a lone "%" does not
    let path = glib::Uri::unescape_string(path, None::<&str>).map_or(path.to_string(), |s| s.to_string());
    Some(format!("{scheme}://{at}{host}/{}", esc(&path, "/!$&'()*+,;=:@~")))
}
/// The kind an address belongs to, among those that can be chosen.
fn kind_of(uri: &str) -> &'static str {
    match uri.split(':').next().unwrap_or("") {
        "sftp" => "sftp",
        "ftp" | "ftps" => "ftp",
        "dav" | "davs" => "davs",
        _ => "smb",
    }
}
/// Only the server is named, not what on it.
fn whole(uri: &str) -> bool {
    uri.starts_with("smb:") && uri.split("://").nth(1).and_then(|r| r.split_once('/')).is_none_or(|(_, p)| p.is_empty())
}
/// Can someone on the way read what is sent?
fn open_talk(uri: &str) -> bool {
    uri.starts_with("ftp:") || uri.starts_with("dav:")
}
/// "photos (nas)" for smb://me@nas/photos
fn call(uri: &str) -> String {
    let rest = uri.split("://").nth(1).unwrap_or(uri);
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = host.rsplit('@').next().unwrap_or(host);
    let last = path.trim_matches('/').rsplit('/').next().unwrap_or("");
    let last = glib::Uri::unescape_string(last, None::<&str>).map_or(last.to_string(), |s| s.to_string());
    if last.is_empty() { host.into() } else { format!("{last} ({host})") }
}

#[derive(Clone, Default)]
struct Login {
    user: String,
    password: String,
    keep: bool,
    /// Told when the user had to correct them.
    fixed: Option<Rc<dyn Fn(&str, &str)>>,
}
enum Fail {
    /// The user was asked something and said no.
    Stopped,
    /// The desktop's part that speaks to servers is not installed.
    Missing,
    Reach,
    Says(String),
}
impl Fail {
    fn text(&self) -> String {
        match self {
            Fail::Stopped => String::new(),
            Fail::Missing => tr("sv_missing").into(),
            Fail::Reach => tr("sv_reach").into(),
            Fail::Says(s) => s.clone(),
        }
    }
}
fn fail(e: glib::Error) -> Fail {
    use gio::IOErrorEnum::*;
    match e.kind::<gio::IOErrorEnum>() {
        Some(Cancelled | FailedHandled) => Fail::Stopped,
        Some(NotSupported) => Fail::Missing,
        Some(HostNotFound | HostUnreachable | NetworkUnreachable | ConnectionRefused | TimedOut) => Fail::Reach,
        _ => Fail::Says(e.message().into()),
    }
}

/// Answers what a server asks on the way in. What is in `login` is offered
/// once; after that the user is asked.
fn answers(parent: &gtk::Window, uri: &str, login: Option<Login>) -> gio::MountOperation {
    let op = gio::MountOperation::new();
    let fixed = login.as_ref().and_then(|l| l.fixed.clone());
    let login = RefCell::new(login);
    let tried = Cell::new(false);
    let (p, name) = (parent.downgrade(), call(uri));
    let secret = !open_talk(uri);
    op.connect_ask_password(move |op, _, user, domain, flags| {
        // or the library's own answer, "not handled", comes right after ours
        op.stop_signal_emission_by_name("ask-password");
        let domain = domain.to_string();
        if let Some(l) = login.take().filter(|l| !l.user.is_empty() || !l.password.is_empty()) {
            tried.set(true);
            return answer(op, &l, &domain);
        }
        let Some(p) = p.upgrade() else { return op.reply(gio::MountOperationResult::Aborted) };
        // a dialog of its own, since the one that began this may be gone
        let d = Dialog::ask(&p, &trn("sv_login", format::isolate(&name)), tr(if tried.get() { "sv_wrong" } else { "sv_login_note" }));
        if !secret {
            d.body.append(&css(wrap_label(tr("sv_open_talk")), "warn small"));
        }
        let (u, pw, keep) = login_fields(&d.body, user);
        let done = Rc::new(Cell::new(false));
        let (o, ok) = (op.clone(), done.clone());
        let (u2, p2, fixed) = (u.clone(), pw.clone(), fixed.clone());
        d.go(tr("sv_connect"), move || {
            ok.set(true);
            if let Some(f) = &fixed {
                f(&u2.text(), &p2.text());
            }
            answer(&o, &Login { fixed: None, user: u2.text().trim().into(), password: p2.text().into(), keep: keep.is_active() }, &domain)
        });
        if flags.contains(gio::AskPasswordFlags::ANONYMOUS_SUPPORTED) {
            let (o, ok) = (op.clone(), done.clone());
            d.button(tr("sv_guest"), "", move || {
                // the window closes before this runs
                ok.set(true);
                o.set_anonymous(true);
                o.reply(gio::MountOperationResult::Handled);
            });
        }
        d.cancel();
        let o = op.clone();
        d.window.connect_close_request(move |_| {
            let (o, done) = (o.clone(), done.clone());
            glib::idle_add_local_once(move || if !done.get() { o.reply(gio::MountOperationResult::Aborted) });
            glib::Propagation::Proceed
        });
        tried.set(true);
        d.window.present();
        if user.is_empty() { u.grab_focus() } else { pw.grab_focus() };
    });
    // an unknown key, a certificate that cannot be checked
    let p = parent.downgrade();
    op.connect_local("ask-question", false, move |v| {
        let op = v[0].get::<gio::MountOperation>().unwrap();
        op.stop_signal_emission_by_name("ask-question");
        let text = v[1].get::<String>().unwrap_or_default();
        let choices = v[2].get::<Vec<String>>().unwrap_or_default();
        let Some(p) = p.upgrade() else {
            op.reply(gio::MountOperationResult::Aborted);
            return None;
        };
        let (head, note) = text.split_once('\n').unwrap_or((&text, ""));
        let d = Dialog::ask(&p, tr("sv_sure"), &format!("{head}\n{note}"));
        let done = Rc::new(Cell::new(false));
        let mut last = None;
        for (i, c) in choices.iter().enumerate() {
            let (op, done) = (op.clone(), done.clone());
            last = Some(d.button(c, "", move || {
                done.set(true);
                op.set_choice(i as i32);
                op.reply(gio::MountOperationResult::Handled);
            }));
        }
        d.window.connect_close_request(move |_| {
            let (o, done) = (op.clone(), done.clone());
            glib::idle_add_local_once(move || if !done.get() { o.reply(gio::MountOperationResult::Aborted) });
            glib::Propagation::Proceed
        });
        d.window.present();
        // "no" comes last, and Enter alone must not say "yes"
        if let Some(b) = last {
            b.grab_focus();
        }
        None
    });
    op
}
fn answer(op: &gio::MountOperation, l: &Login, domain: &str) {
    // DOMAIN\user, as Windows writes it
    let (d, u) = l.user.split_once(['\\', ';']).unwrap_or((domain, &l.user));
    op.set_username(Some(u));
    op.set_domain(Some(d));
    op.set_password(Some(&l.password));
    op.set_password_save(if l.keep { gio::PasswordSave::Permanently } else { gio::PasswordSave::ForSession });
    op.reply(gio::MountOperationResult::Handled);
}
fn login_fields(b: &gtk::Box, user: &str) -> (gtk::Entry, gtk::PasswordEntry, gtk::CheckButton) {
    let head = |t| {
        let l = css(label(tr(t)), "bold");
        l.set_margin_top(6);
        b.append(&l);
    };
    head("sv_user");
    let u = gtk::Entry::new();
    u.set_text(user);
    u.set_activates_default(true);
    describe(&u, tr("sv_user"));
    b.append(&field(&u));
    head("password");
    let p = gtk::PasswordEntry::new();
    p.set_show_peek_icon(true);
    p.set_activates_default(true);
    describe(&p, tr("password"));
    b.append(&p);
    let keep = gtk::CheckButton::with_label(tr("sv_remember"));
    keep.set_active(true);
    keep.set_margin_top(4);
    b.append(&keep);
    (u, p, keep)
}

/// Connects, unless that is done already. Gives the folder with the files.
async fn connect(parent: &gtk::Window, uri: &str, login: Option<Login>) -> Result<PathBuf, Fail> {
    let f = gio::File::for_uri(uri);
    match f.mount_enclosing_volume_future(gio::MountMountFlags::NONE, Some(&answers(parent, uri, login))).await {
        Err(e) if e.matches(gio::IOErrorEnum::AlreadyMounted) => {}
        r => r.map_err(fail)?,
    }
    f.path().ok_or(Fail::Missing)
}
/// What a server has to offer, where only the server was named.
async fn shares(parent: &gtk::Window, uri: &str, login: Option<Login>) -> Result<Vec<(String, String)>, Fail> {
    let f = gio::File::for_uri(uri);
    match f.mount_enclosing_volume_future(gio::MountMountFlags::NONE, Some(&answers(parent, uri, login))).await {
        Err(e) if e.matches(gio::IOErrorEnum::AlreadyMounted) => {}
        r => r.map_err(fail)?,
    }
    let base = uri.trim_end_matches('/');
    let mut v: Vec<_> = list(&f).await.map_err(fail)?.into_iter().filter(|x| !x.0.ends_with('$')).map(|(n, _)| {
        let u = format!("{base}/{}", glib::Uri::escape_string(&n, None::<&str>, false));
        (n, u)
    }).collect();
    v.sort_by_key(|x| x.0.to_lowercase());
    Ok(v)
}
/// Names in a place that is no folder on the disk, and where each one leads.
async fn list(f: &gio::File) -> Result<Vec<(String, String)>, glib::Error> {
    let e = f.enumerate_children_future("standard::name,standard::display-name,standard::target-uri", gio::FileQueryInfoFlags::NONE, glib::Priority::DEFAULT).await?;
    let mut v = vec![];
    loop {
        let l = e.next_files_future(64, glib::Priority::DEFAULT).await?;
        if l.is_empty() {
            return Ok(v);
        }
        v.extend(l.into_iter().map(|i| (i.display_name().to_string(), i.attribute_string("standard::target-uri").unwrap_or_default().to_string())));
    }
}

/// Connects to a server from the sidebar or from an address, and opens it.
/// With `to`, that folder on it is opened.
pub fn open(w: &Rc<Win>, uri: &str, to: Option<PathBuf>) {
    if whole(uri) {
        return dialog(w, uri);
    }
    let (w, uri) = (w.clone(), uri.to_string());
    glib::spawn_future_local(async move {
        let slow = Rc::new(Cell::new(true));
        let (a, s, n) = (w.clone(), slow.clone(), call(&uri));
        glib::timeout_add_local_once(std::time::Duration::from_millis(500), move || if s.get() { a.toast(&trn("sv_connecting", format::isolate(&n))) });
        let r = connect(w.window.upcast_ref(), &uri, None).await;
        slow.set(false);
        match r {
            Ok(p) => {
                config::set(|c| if let Some(s) = c.servers.iter_mut().find(|s| s.uri == uri) { s.path = Some(p.clone()) });
                w.side_changed();
                w.go(&to.unwrap_or(p));
            }
            Err(Fail::Stopped) => {}
            Err(e) => {
                let d = Dialog::ask(&w.window, &trn("sv_failed", format::isolate(&call(&uri))), &e.text());
                let a = w.clone();
                d.go(tr("sv_again"), move || open(&a, &uri, to.clone()));
                d.cancel();
                d.window.present();
            }
        }
    });
}
/// A folder on a server that is not connected now: connects first.
pub fn wake(w: &Rc<Win>, p: &Path) -> bool {
    let Some(s) = config::get(|c| c.servers.iter().find(|s| s.path.as_ref().is_some_and(|d| p.starts_with(d))).cloned()) else { return false };
    if system::mounts().iter().any(|m| p.starts_with(&m.path)) {
        return false;
    }
    open(w, &s.uri, Some(p.into()));
    true
}

fn keep(uri: &str, name: &str, path: PathBuf) {
    config::set(|c| {
        let name = if name.trim().is_empty() { call(uri) } else { name.trim().into() };
        let s = Server { name, uri: uri.into(), path: Some(path) };
        match c.servers.iter_mut().find(|x| x.uri == uri) {
            Some(x) => *x = s,
            None => c.servers.push(s),
        }
    });
}

/// "Connect to a server". `uri` is an address to begin with, or empty.
pub fn dialog(w: &Rc<Win>, uri: &str) {
    let d = Dialog::new(&w.window, tr("sv_title"), 520);
    let head = |t: &str| {
        let l = css(label(t), "bold");
        l.set_margin_top(6);
        l
    };
    let form = vbox(8);
    let near = vbox(4);
    near.set_visible(false);
    form.append(&near);
    form.append(&head(tr("sv_kind")));
    let kinds = hbox(6);
    let kind = Rc::new(Cell::new(if uri.is_empty() { "smb" } else { kind_of(uri) }));
    let note = css(wrap_label(""), "dim small");
    note.set_width_chars(40);
    let warn = css(wrap_label(tr("sv_open_talk")), "warn small");
    let at = gtk::Entry::new();
    at.set_activates_default(true);
    at.set_text(uri);
    describe(&at, tr("sv_address"));
    let all: Rc<Vec<gtk::Button>> = Rc::new(KINDS.iter().map(|k| css(gtk::Button::with_label(tr(k.1)), "seg")).collect());
    let show = {
        let (all, kind, note, warn, at) = (all.clone(), kind.clone(), note.clone(), warn.clone(), at.clone());
        move |k: &'static str| {
            kind.set(k);
            for (b, x) in all.iter().zip(KINDS) {
                if x.0 == k { b.add_css_class("on") } else { b.remove_css_class("on") }
            }
            let (n, eg) = match k {
                "davs" => ("sv_dav_note", "cloud.example.com/dav"),
                "sftp" => ("sv_sftp_note", "server.example.com/home/me"),
                "ftp" => ("sv_ftp_note", "ftp.example.com"),
                _ => ("sv_smb_note", "beestation.local"),
            };
            note.set_text(tr(n));
            at.set_placeholder_text(Some(eg));
            warn.set_visible(address(&at.text(), k, "").is_some_and(|u| open_talk(&u)) || k == "ftp");
        }
    };
    for (b, k) in all.iter().zip(KINDS) {
        let (s, at) = (show.clone(), at.clone());
        b.connect_clicked(move |_| {
            // the address must not go on saying something else
            if let Some((_, r)) = at.text().split_once("://") {
                at.set_text(r);
            }
            s(k.0)
        });
        kinds.append(b);
    }
    form.append(&kinds);
    form.append(&note);
    form.append(&head(tr("sv_address")));
    let f = field(&at);
    // addresses read from the left in every language
    f.set_direction(gtk::TextDirection::Ltr);
    form.append(&f);
    form.append(&warn);
    let s = show.clone();
    let k = kind.clone();
    at.connect_changed(move |e| {
        let t = e.text();
        s(if t.contains("://") { address(&t, "smb", "").map_or(k.get(), |u| kind_of(&u)) } else if t.starts_with("\\\\") { "smb" } else { k.get() })
    });
    show(kind.get());
    let (user, pw, remember) = login_fields(&form, "");
    let who = user.clone();
    let stay = gtk::CheckButton::with_label(tr("sv_keep"));
    stay.set_active(true);
    let name = gtk::Entry::new();
    name.set_activates_default(true);
    name.set_placeholder_text(Some(tr("sv_name")));
    describe(&name, tr("sv_name"));
    let nf = field(&name);
    stay.bind_property("active", &nf, "visible").sync_create().build();
    form.append(&stay);
    form.append(&nf);
    d.body.append(&form);
    let pick = vbox(8);
    pick.set_visible(false);
    d.body.append(&pick);
    let bad = css(wrap_label(""), "warn");
    bad.set_width_chars(40);
    bad.set_visible(false);
    d.body.append(&bad);

    let wait = gtk::Spinner::new();
    wait.bind_property("spinning", &wait, "visible").sync_create().build();
    d.buttons.append(&wait);
    let running: Rc<RefCell<Option<glib::JoinHandle<()>>>> = Rc::default();
    let go = css(button("", Some(tr("sv_connect")), "", || {}), "go");
    let begin: Rc<dyn Fn(String)> = {
        let (w, dw, form, pick, bad, wait, go, running) = (w.clone(), d.window.clone(), form.clone(), pick.clone(), bad.clone(), wait.clone(), go.clone(), running.clone());
        let (u, p) = (user.downgrade(), pw.downgrade());
        let fixed: Rc<dyn Fn(&str, &str)> = Rc::new(move |a, b| if let (Some(u), Some(p)) = (u.upgrade(), p.upgrade()) {
            u.set_text(a);
            p.set_text(b);
        });
        let login = move || Login { fixed: Some(fixed.clone()), user: user.text().trim().into(), password: pw.text().into(), keep: remember.is_active() };
        // a share on the list connects with what was typed for the server
        let again: Rc<RefCell<std::rc::Weak<dyn Fn(String)>>> = Rc::new(RefCell::new(std::rc::Weak::<fn(String)>::new()));
        let me = again.clone();
        let f: Rc<dyn Fn(String)> = Rc::new(move |uri: String| {
            if let Some(r) = running.take() {
                r.abort();
            }
            bad.set_visible(false);
            wait.start();
            go.set_sensitive(false);
            let (w, dw, form, pick, bad, wait, go, me) = (w.clone(), dw.clone(), form.clone(), pick.clone(), bad.clone(), wait.clone(), go.clone(), me.clone());
            let (login, stay, name) = (login(), stay.clone(), name.clone());
            running.replace(Some(glib::spawn_future_local(async move {
                let r = if whole(&uri) {
                    shares(&dw, &uri, Some(login)).await.map(Err)
                } else {
                    connect(&dw, &uri, Some(login)).await.map(Ok)
                };
                wait.stop();
                go.set_sensitive(true);
                let say = |t: &str| {
                    bad.set_text(t);
                    bad.set_visible(!t.is_empty());
                };
                match r {
                    Ok(Ok(p)) => {
                        if stay.is_active() {
                            keep(&uri, &name.text(), p.clone());
                        }
                        dw.close();
                        w.side_changed();
                        w.go(&p);
                    }
                    Ok(Err(v)) if v.is_empty() => say(tr("sv_no_shares")),
                    Ok(Err(v)) => {
                        clear(&pick);
                        pick.append(&wrap_label(&trn("sv_shares", format::isolate(&call(&uri)))));
                        for (n, u) in v {
                            let me = me.clone();
                            pick.append(&css(button("folder", Some(&n), "", move || if let Some(f) = me.borrow().upgrade() { f(u.clone()) }), "share"));
                        }
                        form.set_visible(false);
                        pick.set_visible(true);
                        go.set_visible(false);
                    }
                    Err(e) => say(&e.text()),
                }
            })));
        });
        again.replace(Rc::downgrade(&f));
        f
    };
    let (b, k, a, u, shown) = (begin.clone(), kind.clone(), at.clone(), bad.clone(), form.clone());
    go.connect_clicked(move |_| {
        if !shown.is_visible() {
            return;
        }
        match address(&a.text(), k.get(), &who.text()) {
            Some(uri) => b(uri),
            None => {
                u.set_text(tr("sv_bad_address"));
                u.set_visible(true);
            }
        }
    });
    d.buttons.append(&go);
    d.window.set_default_widget(Some(&go));
    d.cancel();
    let r = running.clone();
    d.window.connect_close_request(move |_| {
        if let Some(r) = r.take() {
            r.abort();
        }
        glib::Propagation::Proceed
    });
    d.window.present();
    at.grab_focus();
    at.set_position(-1);

    // what the network itself tells about
    let (near, at) = (near.downgrade(), at.downgrade());
    glib::spawn_future_local(async move {
        for (n, u) in list(&gio::File::for_uri("network:///")).await.unwrap_or_default().into_iter().filter(|x| KINDS.iter().any(|k| x.1.starts_with(&format!("{}:", k.0))) || x.1.starts_with("dav:")).take(6) {
            let Some(b) = near.upgrade() else { return };
            if b.first_child().is_none() {
                b.append(&css(label(tr("sv_near")), "bold"));
            }
            let at = at.clone();
            b.append(&css(button("net", Some(&n), "", move || if let Some(a) = at.upgrade() { a.set_text(&u) }), "share"));
            b.set_visible(true);
        }
    });
}

/// One line of the sidebar's connected drives and servers.
pub struct Spot {
    pub name: String,
    pub icon: &'static str,
    /// Where it is, if it is connected.
    pub path: Option<PathBuf>,
    pub mount: Option<Mount>,
    pub saved: Option<Server>,
    pub volume: Option<gio::Volume>,
}
pub fn spots() -> Vec<Spot> {
    let (mounts, saved) = (system::mounts(), config::get(|c| c.servers.clone()));
    let of = |s: &Server| s.path.as_ref().and_then(|p| mounts.iter().find(|m| p.starts_with(&m.path))).cloned();
    let mine: Vec<_> = saved.iter().map(|s| (s, of(s))).collect();
    let mut v: Vec<Spot> = mounts
        .iter()
        .filter(|m| !mine.iter().any(|x| x.1.as_ref() == Some(m)))
        .map(|m| Spot { name: m.name.clone(), icon: m.icon, path: Some(m.path.clone()), mount: Some(m.clone()), saved: None, volume: None })
        .collect();
    v.extend(system::volumes().into_iter().map(|x| Spot { name: x.name().into(), icon: "usb", path: None, mount: None, saved: None, volume: Some(x) }));
    v.extend(mine.into_iter().map(|(s, m)| Spot { name: s.name.clone(), icon: "net", path: m.as_ref().and(s.path.clone()), mount: m, saved: Some(s.clone()), volume: None }));
    v
}
/// What a click on such a line does.
pub fn enter(w: &Rc<Win>, path: &Option<PathBuf>, saved: &Option<Server>, volume: &Option<gio::Volume>) {
    if let Some(p) = path {
        return w.go(p);
    }
    if let Some(s) = saved {
        return open(w, &s.uri, None);
    }
    let (Some(v), w) = (volume.clone(), w.clone()) else { return };
    glib::spawn_future_local(async move {
        let r = v.mount_future(gio::MountMountFlags::NONE, Some(&answers(w.window.upcast_ref(), &v.name(), None))).await;
        match r.map_err(fail) {
            Ok(()) => if let Some(p) = v.get_mount().and_then(|m| m.root().path()) { w.go(&p) },
            Err(Fail::Stopped) => {}
            Err(e) => w.toast(&e.text()),
        }
    });
}
pub fn rename(w: &Rc<Win>, s: &Server) {
    let d = Dialog::new(&w.window, tr("rename_side"), 420);
    let e = gtk::Entry::new();
    e.set_text(&s.name);
    e.set_activates_default(true);
    describe(&e, tr("name"));
    d.body.append(&field(&e));
    let (w, uri, e2) = (w.clone(), s.uri.clone(), e.clone());
    d.go(tr("ok"), move || {
        let n = e2.text().trim().to_string();
        config::set(|c| if let Some(s) = c.servers.iter_mut().find(|s| s.uri == uri) { s.name = if n.is_empty() { call(&uri) } else { n } });
        w.side_changed();
    });
    d.cancel();
    d.window.present();
    e.grab_focus();
}
pub fn forget(w: &Rc<Win>, s: &Server) {
    config::set(|c| c.servers.retain(|x| x.uri != s.uri));
    w.side_changed();
}

/// Lets go of a drive or a server, so that it can be unplugged.
pub fn eject(w: &Rc<Win>, m: &Mount, name: &str) {
    // a copy that is cut off here would be left half done
    if work::busy() {
        return w.toast(tr("busy"));
    }
    let Some(g) = system::mount_at(&m.path) else { return };
    let drive = m.icon != "net";
    let (w, path, name) = (w.clone(), m.path.clone(), format::isolate(name));
    let slow = Rc::new(Cell::new(true));
    if drive {
        // what was copied may still be on its way to the drive
        let (a, s, n) = (w.clone(), slow.clone(), name.clone());
        glib::timeout_add_local_once(std::time::Duration::from_millis(600), move || if s.get() { a.toast(&trn("ej_wait", n)) });
    }
    let op = gio::MountOperation::new();
    let users = Rc::new(RefCell::new(Vec::<String>::new()));
    let u = users.clone();
    op.connect_local("show-processes", false, move |v| {
        let op = v[0].get::<gio::MountOperation>().unwrap();
        op.stop_signal_emission_by_name("show-processes");
        u.replace(programs(&v[2]));
        op.reply(gio::MountOperationResult::Aborted);
        None
    });
    glib::spawn_future_local(async move {
        let f = gio::MountUnmountFlags::NONE;
        let r = if drive && g.can_eject() { g.eject_with_operation_future(f, Some(&op)).await } else { g.unmount_with_operation_future(f, Some(&op)).await };
        slow.set(false);
        match r {
            Ok(()) => {
                w.leave(&path);
                sidebar_later(&w);
                w.toast(&trn(if drive { "ej_done" } else { "ej_server" }, name));
            }
            Err(e) => {
                let who = users.take();
                let why = if !who.is_empty() {
                    trn("ej_used_by", who.join(", "))
                } else if e.matches(gio::IOErrorEnum::Busy) || e.matches(gio::IOErrorEnum::FailedHandled) {
                    tr("ej_used").into()
                } else {
                    e.message().to_string()
                };
                let d = Dialog::ask(&w.window, &trn("ej_failed", name), &why);
                d.go(tr("close"), || {});
                d.window.present();
            }
        }
    });
}
fn sidebar_later(w: &Rc<Win>) {
    let w = w.clone();
    glib::idle_add_local_once(move || w.side_changed());
}
/// The names of the programs that a signal lists by number.
fn programs(v: &glib::Value) -> Vec<String> {
    use glib::translate::ToGlibPtr;
    // SAFETY: the signal passes an array of process numbers, alive during the call.
    let ids: Vec<i32> = unsafe {
        let a = glib::gobject_ffi::g_value_get_boxed(v.to_glib_none().0) as *const glib::ffi::GArray;
        if a.is_null() || (*a).data.is_null() { vec![] } else { std::slice::from_raw_parts((*a).data as *const i32, (*a).len as usize).to_vec() }
    };
    let mut n: Vec<String> = ids.iter().filter_map(|i| std::fs::read_to_string(format!("/proc/{i}/comm")).ok()).map(|s| s.trim().to_string()).collect();
    n.sort();
    n.dedup();
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn addresses() {
        let a = |t, k, u| address(t, k, u).unwrap_or_default();
        assert_eq!(a("nas", "smb", ""), "smb://nas/");
        assert_eq!(a(r"\\nas\My Photos", "smb", "idan"), "smb://idan@nas/My%20Photos");
        assert_eq!(a("smb://nas/My%20Photos", "sftp", r"HOME\me"), "smb://HOME;me@nas/My%20Photos");
        assert_eq!(a("https://c.example:8443/dav/me/", "smb", "x@y.z"), "davs://c.example:8443/dav/me/");
        assert_eq!(a("ssh://me:secret@host/home", "smb", ""), "sftp://me@host/home");
        assert_eq!(a("host/תמונות", "sftp", "me@site"), "sftp://me%40site@host/%D7%AA%D7%9E%D7%95%D7%A0%D7%95%D7%AA");
        for bad in ["", "  ", "smb://", "file:///etc", "two words/x", "://x"] {
            assert_eq!(address(bad, "smb", ""), None, "{bad}");
        }
    }
    #[test]
    fn whole_servers_and_names() {
        assert!(whole("smb://nas/") && whole("smb://me@nas") && !whole("smb://nas/a") && !whole("sftp://nas/"));
        assert_eq!(call("smb://me@nas/My%20Photos"), "My Photos (nas)");
        assert_eq!(call("sftp://host/"), "host");
        assert!(open_talk("ftp://x/") && open_talk("dav://x/") && !open_talk("davs://x/") && !open_talk("sftp://x/"));
    }
}
