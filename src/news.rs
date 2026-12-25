//! Says when there is a newer Klasor. Once a day it asks GitHub for the page
//! of the latest release, as a browser would, and reads the number from the
//! address it is sent to. Nothing is downloaded, and nothing is told about
//! the user, the computer or its files.

use crate::config;
use crate::i18n::{tr, trn};
use crate::ui::*;
use crate::window::Win;
use gtk::prelude::*;
use gtk::{gio, glib};
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

const NOW: &str = env!("CARGO_PKG_VERSION");
const HOST: &str = "github.com";
const PATH: &str = "/idanbarir/Klasor";
const DAY: i64 = 24 * 60 * 60;

/// "1.2.3" as numbers; `None` for anything else, also for trial versions.
fn numbers(v: &str) -> Option<Vec<u32>> {
    let n: Vec<u32> = v.split('.').map(|p| p.parse().ok().filter(|_| p.len() < 6 && p.bytes().all(|b| b.is_ascii_digit()))).collect::<Option<_>>()?;
    (2..=4).contains(&n.len()).then_some(n)
}
fn newer(v: &str, than: &str) -> bool {
    matches!((numbers(v), numbers(than)), (Some(a), Some(b)) if a > b)
}
/// The version in the answer, which leads to ".../releases/tag/v1.2.3".
fn read(answer: &str) -> Option<String> {
    let mut l = answer.lines();
    if !l.next()?.split(' ').nth(1)?.starts_with('3') {
        return None;
    }
    let to = l.take_while(|x| !x.trim().is_empty()).find_map(|x| x.split_once(':').filter(|h| h.0.trim().eq_ignore_ascii_case("location")))?.1.trim();
    let v = to.split_once("/releases/tag/v")?.1.split(['?', '#']).next()?;
    numbers(v).map(|_| v.to_string())
}
/// Asks for the latest version. Waits, so not for the thread of the window.
fn ask(host: &str, port: u16, tls: bool, path: &str) -> Option<String> {
    read(&answer(host, port, tls, path).ok()?)
}
fn answer(host: &str, port: u16, tls: bool, path: &str) -> Result<String, glib::Error> {
    let c = gio::SocketClient::new();
    c.set_tls(tls);
    c.set_timeout(15);
    let s = c.connect_to_host(host, port, gio::Cancellable::NONE)?;
    let q = format!("HEAD {path}/releases/latest HTTP/1.1\r\nHost: {host}\r\nUser-Agent: Klasor\r\nAccept: */*\r\nConnection: close\r\n\r\n");
    s.output_stream().write_all(q.as_bytes(), gio::Cancellable::NONE)?;
    let (i, mut all) = (s.input_stream(), vec![]);
    while all.len() < 64 * 1024 && !all.windows(4).any(|w| w == b"\r\n\r\n") {
        let b = i.read_bytes(8192, gio::Cancellable::NONE)?;
        if b.is_empty() {
            break;
        }
        all.extend_from_slice(&b);
    }
    Ok(String::from_utf8_lossy(&all).into_owned())
}

/// A newer version, if one was heard of.
pub fn latest() -> Option<String> {
    Some(config::get(|c| c.news_last.clone())).filter(|v| newer(v, NOW))
}
/// The same, if the user wants to be told.
pub fn known() -> Option<String> {
    latest().filter(|v| config::get(|c| c.news && c.news_skip != *v))
}
/// Asks now, and says if there was an answer.
pub async fn check() -> bool {
    let (tx, rx) = async_channel::bounded(1);
    std::thread::spawn(move || { let _ = tx.send_blocking(ask(HOST, 443, true, PATH)); });
    let v = rx.recv().await.ok().flatten();
    let now = glib::real_time() / 1_000_000;
    // without an answer, too: one try a day is enough
    config::set(|c| {
        c.news_at = now;
        if let Some(v) = &v {
            c.news_last = v.clone();
        }
    });
    v.is_some()
}
/// Asks once a day, as long as Klasor is open.
pub fn start() {
    thread_local!(static ON: Cell<bool> = const { Cell::new(false) });
    if ON.replace(true) {
        return;
    }
    let look = move || {
        let now = glib::real_time() / 1_000_000;
        // a clock that was set back does not stop it for good
        let due = config::get(|c| c.news && !(0..DAY).contains(&(now - c.news_at)));
        if !due || !gio::NetworkMonitor::default().is_network_available() {
            return;
        }
        glib::spawn_future_local(async move {
            check().await;
            crate::windows().iter().for_each(|w| w.news_changed());
        });
    };
    // the first folder comes before this
    let l = look.clone();
    glib::timeout_add_local_once(Duration::from_secs(8), l);
    glib::timeout_add_local(Duration::from_secs(60 * 60), move || {
        look();
        glib::ControlFlow::Continue
    });
}
/// What to do about it.
pub fn show(w: &Rc<Win>, v: &str) {
    let d = Dialog::ask(&w.window, &trn("nw_title", v), &trn("nw_note", NOW));
    d.body.append(&css(wrap_label(tr("nw_how")), "dim"));
    let (w2, v2) = (w.clone(), v.to_string());
    d.button(tr("nw_skip"), "", move || {
        config::set(|c| c.news_skip = v2.clone());
        w2.news_changed();
    });
    d.cancel();
    let (win, v) = (w.window.clone(), v.to_string());
    d.go(tr("nw_get"), move || {
        gtk::UriLauncher::new(&format!("{}/releases/tag/v{v}", env!("CARGO_PKG_REPOSITORY"))).launch(Some(&win), gio::Cancellable::NONE, |_| ());
    });
    d.window.present();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    #[test]
    fn versions() {
        assert!(newer("0.19.0", "0.18.9") && newer("1.0.0", "0.99.9") && newer("0.10.0", "0.9.0") && newer("1.0.1", "1.0"));
        assert!(!newer("0.18.0", "0.18.0") && !newer("0.9.0", "0.10.0"));
        for bad in ["", "1", "1.0-beta", "1..0", "1.0/../x", "+1.0", "99999999999.0", "1.0\r"] {
            assert!(!newer(bad, "0.1.0"), "{bad}");
        }
    }
    #[test]
    fn answers() {
        let to = |l: &str| read(&format!("HTTP/1.1 302 Found\r\nServer: x\r\n{l}\r\n\r\nlocation: /releases/tag/v9.9.9\r\n"));
        assert_eq!(to("Location: https://github.com/a/b/releases/tag/v1.2.3").as_deref(), Some("1.2.3"));
        assert_eq!(to("location:https://github.com/a/b/releases/tag/v1.2.3").as_deref(), Some("1.2.3"));
        assert_eq!(to("Location: https://github.com/a/b/releases/tag/v1.2.3?x=y").as_deref(), Some("1.2.3"));
        // no release yet, one with another name, and a page that is not there
        assert_eq!(to("Location: https://github.com/a/b/releases"), None);
        assert_eq!(to("Location: https://github.com/a/b/releases/tag/v1.2.3-rc1"), None);
        assert_eq!(to("X: y"), None);
        assert_eq!(read("HTTP/1.1 404 Not Found\r\nLocation: /releases/tag/v1.2.3\r\n\r\n"), None);
        assert_eq!(read(""), None);
    }
    #[test]
    fn asks_and_reads() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let t = std::thread::spawn(move || {
            let mut s = l.accept().unwrap().0;
            let mut b = [0; 2048];
            let n = s.read(&mut b).unwrap();
            // in two parts, as it may come over the net
            s.write_all(b"HTTP/1.1 302 Found\r\nLoca").unwrap();
            std::thread::sleep(Duration::from_millis(30));
            s.write_all(b"tion: https://github.com/x/releases/tag/v7.8.9\r\n\r\n").unwrap();
            String::from_utf8_lossy(&b[..n]).into_owned()
        });
        assert_eq!(ask("127.0.0.1", port, false, PATH).as_deref(), Some("7.8.9"));
        let q = t.join().unwrap();
        assert!(env!("CARGO_PKG_REPOSITORY").ends_with(&format!("{HOST}{PATH}")));
        assert!(q.starts_with("HEAD /idanbarir/Klasor/releases/latest HTTP/1.1\r\n"), "{q}");
    }
    /// Needs the net, so it runs only when asked for.
    #[test]
    #[ignore]
    fn github_answers() {
        let a = answer(HOST, 443, true, "/cli/cli");
        assert!(a.as_ref().is_ok_and(|a| read(a).is_some()), "{a:?}");
    }
}
