//! Talking to the rest of the desktop: apps, terminals, places, clipboard.

use crate::config::Side;
use crate::files::Entry;
use crate::i18n::tr;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn special(id: &str) -> Option<PathBuf> {
    use glib::UserDirectory::*;
    let home = glib::home_dir();
    let d = match id {
        "home" => return Some(home),
        "disk" => return Some("/".into()),
        "trash" => return Some(glib::user_data_dir().join("Trash/files")),
        "desktop" => Desktop,
        "documents" => Documents,
        "downloads" => Downloads,
        "pictures" => Pictures,
        "music" => Music,
        "videos" => Videos,
        _ => return None,
    };
    // an unset folder points at home; showing home twice helps nobody
    glib::user_special_dir(d).filter(|p| *p != home)
}
pub const PLACES: &[&str] = &["home", "desktop", "documents", "downloads", "pictures", "music", "videos", "disk", "trash"];
pub fn place_of(p: &Path) -> Option<&'static str> {
    PLACES.iter().copied().find(|id| special(id).as_deref() == Some(p))
}
/// The folder's name as shown in tabs, the path bar and the sidebar.
pub fn title(p: &Path) -> String {
    if let Some(id) = place_of(p) {
        return tr(id).into();
    }
    if let Some(m) = mounts().into_iter().find(|m| m.path == p) {
        return m.name;
    }
    p.file_name().map_or("/".into(), |s| crate::format::name(&s.to_string_lossy(), true, true))
}
pub fn icon_of(p: &Path) -> &'static str {
    place_of(p).unwrap_or_else(|| mounts().iter().find(|m| m.path == p).map_or("folder", |m| m.icon))
}
pub fn side_path(s: &Side) -> Option<PathBuf> {
    s.path.clone().or_else(|| special(s.id.as_deref()?))
}

#[derive(Clone, PartialEq)]
pub struct Mount {
    pub name: String,
    pub path: PathBuf,
    pub icon: &'static str,
}
thread_local!(static MON: gio::VolumeMonitor = gio::VolumeMonitor::get());
/// Drives and servers that are connected right now.
pub fn mounts() -> Vec<Mount> {
    MON.with(|m| {
        m.mounts()
            .into_iter()
            .filter(|m| !m.is_shadowed())
            .filter_map(|m| {
                let r = m.root();
                let icon = if matches!(r.uri_scheme().as_deref(), Some("file") | None) { "usb" } else { "net" };
                Some(Mount { name: m.name().into(), path: r.path()?, icon })
            })
            .collect()
    })
}
pub fn watch_mounts(f: impl Fn() + Clone + 'static) {
    MON.with(|m| {
        let (a, b) = (f.clone(), f.clone());
        m.connect_mount_added(move |_, _| a());
        m.connect_mount_removed(move |_, _| b());
        m.connect_mount_changed(move |_, _| f());
    });
}

pub fn content_type(e: &Entry) -> glib::GString {
    if e.is_dir {
        return "inode/directory".into();
    }
    gio::content_type_guess(Some(&e.name), &[]).0
}
pub fn default_app(e: &Entry) -> Option<gio::AppInfo> {
    let t = content_type(e);
    gio::AppInfo::default_for_type(&t, false)
}
pub fn launch(app: &gio::AppInfo, p: &[PathBuf], d: &gdk::Display) -> bool {
    let f: Vec<_> = p.iter().map(|p| glib::filename_to_uri(p, None).map(|s| s.to_string()).unwrap_or_default()).collect();
    let u: Vec<&str> = f.iter().map(|s| s.as_str()).collect();
    app.launch_uris(&u, Some(&d.app_launch_context())).is_ok()
}

/// Program, name shown, and how it is told where to start.
const TERMINALS: &[(&str, &str, &[&str])] = &[
    ("gnome-terminal", "GNOME Terminal", &["--working-directory={}"]),
    ("ptyxis", "Ptyxis", &["--new-window", "--working-directory={}"]),
    ("kgx", "Console", &["--working-directory={}"]),
    ("ghostty", "Ghostty", &["--working-directory={}"]),
    ("konsole", "Konsole", &["--workdir", "{}"]),
    ("tilix", "Tilix", &["--working-directory={}"]),
    ("kitty", "Kitty", &["--directory={}"]),
    ("alacritty", "Alacritty", &["--working-directory", "{}"]),
    ("xfce4-terminal", "Xfce Terminal", &["--working-directory={}"]),
    ("wezterm", "WezTerm", &["start", "--cwd", "{}"]),
    ("x-terminal-emulator", "Terminal", &[]),
];
pub fn terminals() -> Vec<(&'static str, &'static str)> {
    TERMINALS.iter().filter(|t| glib::find_program_in_path(t.0).is_some()).map(|t| (t.0, t.1)).collect()
}
pub fn terminal(dir: &Path, want: &str) -> bool {
    let have = terminals();
    let Some(id) = have.iter().find(|t| t.0 == want).or(have.first()).map(|t| t.0) else { return false };
    let t = TERMINALS.iter().find(|t| t.0 == id).unwrap();
    let mut c = Command::new(t.0);
    for a in t.2 {
        // built from OsString so that any folder name arrives intact
        match a.strip_suffix("{}") {
            Some(pre) => {
                let mut s = std::ffi::OsString::from(pre);
                s.push(dir);
                c.arg(s)
            }
            None => c.arg(a),
        };
    }
    match c.current_dir(dir).spawn() {
        Ok(mut ch) => {
            std::thread::spawn(move || ch.wait());
            true
        }
        Err(_) => false,
    }
}

pub fn file_list(p: &[PathBuf]) -> gdk::ContentProvider {
    let f: Vec<gio::File> = p.iter().map(gio::File::for_path).collect();
    gdk::ContentProvider::for_value(&gdk::FileList::from_array(&f).to_value())
}
/// "/home/x/a" as typed by people: accepts ~ and file:// addresses.
pub fn typed_path(s: &str, here: &Path) -> PathBuf {
    let s = s.trim();
    if let Some(r) = s.strip_prefix('~').filter(|r| r.is_empty() || r.starts_with('/')) {
        return glib::home_dir().join(r.trim_start_matches('/'));
    }
    if s.starts_with("file://") {
        if let Ok((p, _)) = glib::filename_from_uri(s) {
            return p;
        }
    }
    here.join(s)
}
