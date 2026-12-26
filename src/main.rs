//! Klasor, a file manager for Linux.

mod blank;
mod cols;
mod compare;
mod config;
mod desktop;
mod dialogs;
mod diff;
mod drive;
mod facts;
mod files;
mod find;
mod format;
mod grid;
mod i18n;
mod icons;
mod keys;
mod doc;
mod look;
mod names;
mod news;
mod ops;
mod pdf;
mod scan;
mod server;
mod sheet;
mod shot;
mod space;
mod own;
mod pack;
mod pick;
mod pool;
mod portal;
mod sidebar;
mod symbols;
mod system;
mod tagging;
mod tags;
mod tab;
mod tabrow;
mod theme;
mod tour;
mod thumbs;
mod ui;
mod window;
mod vault;
mod work;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

pub const APP_ID: &str = "io.github.idanbarir.Klasor";

thread_local!(static WINS: RefCell<Vec<Rc<window::Win>>> = const { RefCell::new(vec![]) });
/// The windows that are open.
pub fn windows() -> Vec<Rc<window::Win>> {
    WINS.with_borrow(|w| w.iter().filter(|w| w.window.application().is_some()).cloned().collect())
}

fn main() -> glib::ExitCode {
    if std::env::args().any(|a| a == "--version") {
        println!("klasor {}", version());
        return glib::ExitCode::SUCCESS;
    }
    glib::set_application_name("Klasor");
    // Klasor shows its own windows and must not ask itself for them
    // SAFETY: nothing else runs yet.
    unsafe { std::env::remove_var("GTK_USE_PORTAL") };
    match std::env::args().nth(1).as_deref() {
        Some("--service") => return desktop::service(),
        Some("--portal") => return portal::main(),
        _ => {}
    }
    let app = gtk::Application::new(Some(APP_ID), gio::ApplicationFlags::HANDLES_COMMAND_LINE);
    app.connect_startup(|_| window::init(&gdk::Display::default().expect("no display")));
    app.connect_command_line(|a, c| {
        let mut how = Look::Open;
        let mut v = vec![];
        for x in c.arguments().into_iter().skip(1) {
            match x.to_str() {
                Some("--select") => how = Look::Select,
                Some("--properties") => how = Look::Properties,
                _ => v.push((c.create_file_for_arg(&x), how)),
            }
        }
        show(a, v);
        glib::ExitCode::SUCCESS.into()
    });
    app.run()
}
/// What to do with an address given on the command line.
#[derive(Clone, Copy, PartialEq)]
enum Look {
    Open,
    Select,
    Properties,
}
/// Folders asked for while Klasor is running open as tabs of its window.
fn show(app: &gtk::Application, v: Vec<(gio::File, Look)>) {
    let asked = !v.is_empty();
    let mut servers = vec![];
    let v: Vec<_> = v.into_iter().filter_map(|(f, l)| match f.path() {
        Some(p) => Some((p, l)),
        None if f.uri_scheme().as_deref() == Some("trash") => system::special("trash").map(|p| (p, Look::Open)),
        None => {
            match server::address(&f.uri(), "smb", "") {
                Some(u) => servers.push(u),
                // phones that are not mounted: not yet for Klasor
                None => system::hand_over(&f.uri()),
            }
            None
        }
    }).collect();
    if asked && v.is_empty() && servers.is_empty() {
        return;
    }
    let have = WINS.with_borrow_mut(|w| {
        w.retain(|w| w.window.application().is_some());
        w.last().cloned()
    });
    let w = have.filter(|_| asked).unwrap_or_else(|| {
        // a second window starts empty, not as a copy of the first
        let first = WINS.with_borrow(|w| w.is_empty());
        if first {
            news::start();
            std::thread::spawn(|| {
                let o = ops::Ops::user();
                o.forget_glances(&work::glances());
                o.forget_glances(&work::glances_of_vaults())
            });
        }
        let w = window::Win::new(app, first, asked);
        WINS.with_borrow_mut(|v| v.push(w.clone()));
        w
    });
    let mut picked: Vec<PathBuf> = vec![];
    for (p, l) in v {
        if l == Look::Open && (p.is_dir() || matches!(system::place_of(&p), Some("trash" | "recent")) || system::is_list(&p) || pack::split(&p).is_some()) {
            w.show_folder(p);
        } else if p.parent().is_some() {
            if l == Look::Properties {
                dialogs::properties(&w, &files::Entry::new(p.clone()));
            }
            picked.push(p);
        }
    }
    if !picked.is_empty() {
        w.show_files(picked);
    }
    w.ensure_tab();
    w.window.present();
    if !asked {
        tour::offer(&w);
    }
    servers.iter().for_each(|u| server::open(&w, u, None));
}

/// The number of this version. Everything before 1.0 is a beta, and says so.
pub fn version() -> String {
    let n = env!("CARGO_PKG_VERSION");
    if n.starts_with("0.") { format!("{n} {}", i18n::tr("beta")) } else { n.into() }
}

#[cfg(test)]
mod tests {
    /// Only ops.rs touches files; config.rs writes Klasor's own settings, and
    /// desktop.rs the few that make it part of the desktop.
    #[test]
    fn only_ops_changes_files() {
        let bad = ["fs::write", "fs::remove", "fs::rename", "fs::copy", "fs::create", "File::create", "OpenOptions", "set_permissions", "set_len", "move_(", "copy_async", "make_directory", "replace_contents", "hard_link"];
        for f in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src")).unwrap().flatten() {
            let n = f.file_name().into_string().unwrap();
            if n == "config.rs" || n == "desktop.rs" || n == "ops.rs" || n == "main.rs" || !n.ends_with(".rs") {
                continue;
            }
            let s = std::fs::read_to_string(f.path()).unwrap();
            let code = s.split("#[cfg(test)]").next().unwrap();
            for b in bad {
                assert!(!code.contains(b), "{n} uses {b}");
            }
        }
    }
}
