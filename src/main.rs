//! Klasor, a file manager for Linux.

mod config;
mod dialogs;
mod facts;
mod files;
mod format;
mod i18n;
mod icons;
mod keys;
mod ops;
mod pool;
mod sidebar;
mod symbols;
mod system;
mod tab;
mod theme;
mod thumbs;
mod ui;
mod window;
mod work;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

pub const APP_ID: &str = "io.github.idanbarir.Klasor";

thread_local!(static WINS: RefCell<Vec<Rc<window::Win>>> = const { RefCell::new(vec![]) });

fn main() -> glib::ExitCode {
    if std::env::args().any(|a| a == "--version") {
        println!("klasor {}", env!("CARGO_PKG_VERSION"));
        return glib::ExitCode::SUCCESS;
    }
    glib::set_application_name("Klasor");
    let app = gtk::Application::new(Some(APP_ID), gio::ApplicationFlags::HANDLES_OPEN);
    app.connect_startup(|_| window::init(&gdk::Display::default().expect("no display")));
    app.connect_activate(|a| show(a, vec![]));
    app.connect_open(|a, f, _| {
        let p = f.iter().filter_map(|f| f.path()).map(|p| if p.is_dir() { p } else { p.parent().map(Into::into).unwrap_or(p) }).collect();
        show(a, p)
    });
    app.run()
}
/// Folders asked for while Klasor is running open as tabs of its window.
fn show(app: &gtk::Application, p: Vec<PathBuf>) {
    let have = WINS.with_borrow_mut(|w| {
        w.retain(|w| w.window.application().is_some());
        w.last().cloned()
    });
    if let Some(w) = have.filter(|_| !p.is_empty()) {
        p.into_iter().for_each(|p| w.show_folder(p));
        return w.window.present();
    }
    // a second window starts empty, not as a copy of the first
    let first = WINS.with_borrow(|w| w.is_empty());
    let w = window::Win::new(app, p, first);
    WINS.with_borrow_mut(|v| v.push(w.clone()));
    w.window.present();
}

#[cfg(test)]
mod tests {
    /// Only ops.rs touches files, and only config.rs its own settings.
    #[test]
    fn only_ops_changes_files() {
        let bad = ["fs::write", "fs::remove", "fs::rename", "fs::copy", "fs::create", "File::create", "OpenOptions", "set_permissions", "set_len", "move_(", "copy_async", "make_directory", "replace_contents", "hard_link"];
        for f in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src")).unwrap().flatten() {
            let n = f.file_name().into_string().unwrap();
            if n == "config.rs" || n == "ops.rs" || n == "main.rs" || !n.ends_with(".rs") {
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
