//! Talking to the rest of the desktop: apps, terminals, places, clipboard.

use crate::config::Side;
use crate::files::Entry;
use crate::i18n::tr;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Stands for the list of recent files. Not a folder: nothing is there.
pub const RECENT: &str = "/klasor:recent";
pub fn is_recent(p: &Path) -> bool {
    p == Path::new(RECENT)
}
/// A list of files from all over, which only looks like a folder.
pub fn is_list(p: &Path) -> bool {
    is_recent(p) || crate::tags::of_page(p).is_some()
}
/// Files opened lately, here and in other apps, and when: the list that all
/// apps on the desktop share. `None` if the system is told not to keep one.
pub fn recent() -> Option<Vec<(PathBuf, i64)>> {
    if !keeps_recent() {
        return None;
    }
    let used = |i: &gtk::RecentInfo| i.visited().to_unix().max(i.modified().to_unix());
    let mut v: Vec<_> = gtk::RecentManager::default().items().iter().filter(|i| i.is_local() && !i.is_private_hint()).filter_map(|i| Some((glib::filename_from_uri(&i.uri()).ok()?.0, used(i)))).collect();
    v.sort_by_key(|x| std::cmp::Reverse(x.1));
    v.truncate(500);
    Some(v)
}
fn keeps_recent() -> bool {
    gtk::Settings::default().is_none_or(|s| s.is_gtk_recent_files_enabled())
}
fn uri(p: &Path) -> Option<glib::GString> {
    glib::filename_to_uri(p, None).ok()
}
fn note_recent(p: &Path) {
    // copies out of an archive are gone tomorrow, and a vault keeps its secrets
    if keeps_recent() && p.is_file() && !p.starts_with(crate::work::glances()) && !crate::vault::inside(p) {
        if let Some(u) = uri(p) {
            gtk::RecentManager::default().add_item(&u);
        }
    }
}
/// Takes files off the list; the files stay.
pub fn forget_recent(p: &[PathBuf]) {
    p.iter().filter_map(|p| uri(p)).for_each(|u| { let _ = gtk::RecentManager::default().remove_item(&u); });
}
pub fn clear_recent() {
    let _ = gtk::RecentManager::default().purge_items();
}
/// A file on the list has a new name.
pub fn follow_recent(from: &Path, to: &Path) {
    if let (Some(a), Some(b)) = (uri(from), uri(to)) {
        let m = gtk::RecentManager::default();
        if m.has_item(&a) {
            let _ = m.move_item(&a, Some(&b));
        }
    }
}
pub fn watch_recent(f: impl Fn() + 'static) {
    gtk::RecentManager::default().connect_changed(move |_| f());
}

/// The name of a user of this computer.
pub fn owner(uid: u32) -> String {
    thread_local!(static KNOWN: std::cell::RefCell<std::collections::HashMap<u32, String>> = std::cell::RefCell::default());
    KNOWN.with_borrow_mut(|k| k.entry(uid).or_insert_with(|| {
        let find = |s: String| s.lines().find_map(|l| { let f: Vec<_> = l.split(':').collect(); (f.get(2)?.parse::<u32>().ok()? == uid).then(|| f[0].to_string()) });
        std::fs::read_to_string("/etc/passwd").ok().and_then(find).unwrap_or(uid.to_string())
    }).clone())
}

/// The user's folder of templates. Unset, it points at the home folder.
pub fn templates() -> Option<PathBuf> {
    glib::user_special_dir(glib::UserDirectory::Templates).filter(|p| *p != glib::home_dir())
}

pub fn special(id: &str) -> Option<PathBuf> {
    use glib::UserDirectory::*;
    let home = glib::home_dir();
    let d = match id {
        "home" => return Some(home),
        "recent" => return Some(RECENT.into()),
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
pub const PLACES: &[&str] = &["home", "recent", "desktop", "documents", "downloads", "pictures", "music", "videos", "disk", "trash"];
pub fn place_of(p: &Path) -> Option<&'static str> {
    PLACES.iter().copied().find(|id| special(id).as_deref() == Some(p))
}
/// The folder's name as shown in tabs, the path bar and the sidebar.
pub fn title(p: &Path) -> String {
    if let Some(id) = place_of(p) {
        return tr(id).into();
    }
    if let Some(n) = crate::tags::of_page(p) {
        return crate::tags::get(n).map_or(n.into(), |t| t.label());
    }
    if let Some(s) = crate::config::get(|c| c.servers.iter().find(|s| s.path.as_deref() == Some(p)).map(|s| s.name.clone())) {
        return s;
    }
    if let Some(m) = mounts().into_iter().find(|m| m.path == p) {
        return m.name;
    }
    if crate::ops::Ops::user().is_trash(p) {
        return tr("trash").into();
    }
    p.file_name().map_or("/".into(), |s| crate::format::name(&s.to_string_lossy(), true, true))
}
pub fn icon_of(p: &Path) -> &'static str {
    if crate::tags::of_page(p).is_some() {
        return "l/tag";
    }
    if crate::vault::is_top(p) {
        return "l/lock-open";
    }
    if p.file_name().is_some_and(|n| crate::pack::is_archive(&n.to_string_lossy())) && p.is_file() {
        return "box";
    }
    if crate::config::get(|c| c.servers.iter().any(|s| s.path.as_deref() == Some(p))) {
        return "net";
    }
    place_of(p).unwrap_or_else(|| mounts().iter().find(|m| m.path == p).map_or("folder", |m| m.icon))
}
pub fn side_path(s: &Side) -> Option<PathBuf> {
    s.path.clone().or_else(|| special(s.id.as_deref()?))
}

#[derive(Clone, PartialEq, Debug)]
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
/// A path as people read it: a folder on a server begins with the name of the
/// server, not with where the system happens to show it.
pub fn shown(p: &Path) -> String {
    if let Some(r) = p.strip_prefix(crate::vault::root()).ok().filter(|r| !r.as_os_str().is_empty()) {
        return crate::format::ltr(&r.to_string_lossy());
    }
    if !is_far(p) {
        return crate::format::ltr(&p.to_string_lossy());
    }
    if p.file_name().is_some_and(|n| n == "gvfs") {
        return String::new();
    }
    match mounts().into_iter().find_map(|m| Some((title(&m.path), p.strip_prefix(&m.path).ok()?.to_path_buf()))) {
        Some((n, rest)) if rest.as_os_str().is_empty() => crate::format::ltr(&n),
        Some((n, rest)) => crate::format::ltr(&format!("{n}/{}", rest.to_string_lossy())),
        None => crate::format::ltr(&p.to_string_lossy()),
    }
}
/// Is it on a server, where looking at everything takes long?
pub fn is_far(p: &Path) -> bool {
    p.components().any(|c| c.as_os_str() == "gvfs")
}
/// Drives that are plugged in but not opened yet.
pub fn volumes() -> Vec<gio::Volume> {
    MON.with(|m| m.volumes().into_iter().filter(|v| v.can_mount() && v.get_mount().is_none()).collect())
}
pub fn mount_at(p: &Path) -> Option<gio::Mount> {
    MON.with(|m| m.mounts().into_iter().find(|m| m.root().path().as_deref() == Some(p)))
}
pub fn watch_mounts(f: impl Fn() + Clone + 'static) {
    MON.with(|m| {
        let (a, b) = (f.clone(), f.clone());
        m.connect_mount_added(move |_, _| a());
        m.connect_mount_removed(move |_, _| b());
        let (c, d) = (f.clone(), f.clone());
        m.connect_volume_added(move |_, _| c());
        m.connect_volume_removed(move |_, _| d());
        m.connect_mount_changed(move |_, _| f());
    });
}

/// Full-colour icons of the desktop's icon theme.
pub fn icon_names() -> Vec<String> {
    let Some(d) = gdk::Display::default() else { return vec![] };
    let mut v: Vec<String> = gtk::IconTheme::for_display(&d).icon_names().into_iter().map(|n| n.to_string()).filter(|n| !n.contains("symbolic") && !n.ends_with("-rtl")).collect();
    v.sort();
    v.dedup();
    v
}
/// Some names in a theme have no picture in full colour, or none at all.
pub fn has_picture(n: &str) -> bool {
    let Some(d) = gdk::Display::default() else { return false };
    let i = gtk::IconTheme::for_display(&d).lookup_icon(n, &[], 32, 1, gtk::TextDirection::None, gtk::IconLookupFlags::empty());
    i.file().and_then(|f| f.path()).is_some_and(|p| p.is_file() && p.file_stem().is_some_and(|s| s != "image-missing" && !s.to_string_lossy().ends_with("symbolic")))
}
/// Folders, the home folder, drives and the like.
pub fn is_place_icon(n: &str) -> bool {
    !["-new", "-drag-accept", "-visiting"].iter().any(|x| n.contains(x)) && ["folder", "user-home", "user-desktop", "user-trash", "user-bookmarks", "drive-", "network-server", "network-workgroup", "computer", "inode-directory"].iter().any(|p| n.starts_with(p))
}
/// Cloud services whose icon this computer already has, from its icon theme,
/// its installed apps or the programs that start with the session. Klasor does
/// not ship them: they are other companies' marks.
pub fn clouds() -> Vec<(&'static str, String)> {
    const KNOWN: &[(&str, &[&str])] = &[
        ("kDrive", &["kdrive", "infomaniak"]),
        ("Google Drive", &["google-drive", "googledrive", "google drive"]),
        ("Dropbox", &["dropbox"]),
        ("OneDrive", &["onedrive", "skydrive"]),
        ("Nextcloud", &["nextcloud"]),
        ("ownCloud", &["owncloud"]),
        ("Proton Drive", &["proton-drive", "protondrive", "proton drive"]),
        ("pCloud", &["pcloud"]),
        ("MEGA", &["megasync", "mega"]),
        ("iCloud", &["icloud"]),
        ("Box", &["box-sync", "boxdrive"]),
        ("Synology", &["synology-drive", "synologydrive", "synology"]),
        ("Seafile", &["seafile"]),
        ("Syncthing", &["syncthing"]),
        ("Insync", &["insync"]),
        ("Filen", &["filen"]),
        ("Internxt", &["internxt"]),
        ("Koofr", &["koofr"]),
    ];
    let mut have: Vec<(String, String)> = gio::AppInfo::all()
        .into_iter()
        .filter_map(|a| Some((format!("{} {}", a.id().unwrap_or_default(), a.name()).to_lowercase(), gio::prelude::IconExt::to_string(&a.icon()?)?.to_string())))
        .collect();
    // AppImages often register only here
    for f in std::fs::read_dir(glib::user_config_dir().join("autostart")).into_iter().flatten().flatten() {
        let Ok(s) = std::fs::read_to_string(f.path()) else { continue };
        let get = |k: &str| s.lines().find_map(|l| l.strip_prefix(k)).unwrap_or("").trim().to_string();
        let (n, i) = (get("Name="), get("Icon="));
        if !i.is_empty() {
            have.push((format!("{} {n}", f.file_name().to_string_lossy()).to_lowercase(), i));
        }
    }
    let theme = gdk::Display::default().map(|d| gtk::IconTheme::for_display(&d));
    let names: Vec<String> = theme.iter().flat_map(|t| t.icon_names()).map(|n| n.to_string()).collect();
    let usable = |i: &str| i.starts_with('/') && Path::new(i).is_file() || theme.as_ref().is_some_and(|t| t.has_icon(i));
    // whole words, so that "mega" does not find "omega"
    let word = |s: &str, k: &str| s.match_indices(k).any(|(i, _)| !s[..i].ends_with(char::is_alphanumeric) && !s[i + k.len()..].starts_with(char::is_alphanumeric));
    KNOWN
        .iter()
        .filter_map(|(label, keys)| {
            let app = have.iter().find(|(n, i)| keys.iter().any(|k| word(n, k)) && usable(i)).map(|x| x.1.clone());
            let themed = || keys.iter().find_map(|k| names.iter().find(|n| n.to_lowercase() == *k).or_else(|| names.iter().find(|n| word(&n.to_lowercase(), k) && !n.ends_with("-symbolic")))).cloned();
            Some((*label, format!("gicon:{}", app.or_else(themed)?)))
        })
        .collect()
}

pub fn content_type(e: &Entry) -> glib::GString {
    if e.is_dir {
        return "inode/directory".into();
    }
    type_of_name(&e.name)
}
/// The type that a file name stands for. The binding always passes contents,
/// and empty contents turn some names (*.png) into "an empty file".
pub fn type_of_name(name: &str) -> glib::GString {
    use glib::translate::{from_glib_full, ToGlibPtr};
    // SAFETY: the name is copied for the call; no contents and no answer to
    // "uncertain" are allowed by the function.
    unsafe { from_glib_full(gio::ffi::g_content_type_guess(name.to_glib_none().0, std::ptr::null(), 0, std::ptr::null_mut())) }
}
pub fn default_app(e: &Entry) -> Option<gio::AppInfo> {
    let t = content_type(e);
    gio::AppInfo::default_for_type(&t, false)
}
pub fn launch(app: &gio::AppInfo, p: &[PathBuf], d: &gdk::Display) -> bool {
    let f: Vec<_> = p.iter().map(|p| glib::filename_to_uri(p, None).map(|s| s.to_string()).unwrap_or_default()).collect();
    let u: Vec<&str> = f.iter().map(|s| s.as_str()).collect();
    let ok = app.launch_uris(&u, Some(&d.app_launch_context())).is_ok();
    if ok {
        p.iter().for_each(|p| note_recent(p));
    }
    ok
}

/// Opens an address that Klasor cannot show with the usual file manager.
pub fn hand_over(uri: &str) {
    let old = crate::config::get(|c| c.files_before.clone()).unwrap_or("org.gnome.Nautilus.desktop".into());
    if let Some(a) = gio::AppInfo::all().into_iter().find(|a| a.id().as_deref() == Some(&old)) {
        let _ = a.launch_uris(&[uri], gio::AppLaunchContext::NONE);
    }
}

/// Program, name shown, and how it is told where to start.
/// The last is what stands before a command to run in it.
const TERMINALS: &[(&str, &str, &[&str], &[&str])] = &[
    ("gnome-terminal", "GNOME Terminal", &["--working-directory={}"], &["--"]),
    ("ptyxis", "Ptyxis", &["--new-window", "--working-directory={}"], &["--"]),
    ("kgx", "Console", &["--working-directory={}"], &["-e"]),
    ("ghostty", "Ghostty", &["--working-directory={}"], &["-e"]),
    ("konsole", "Konsole", &["--workdir", "{}"], &["-e"]),
    ("tilix", "Tilix", &["--working-directory={}"], &["-e"]),
    ("kitty", "Kitty", &["--directory={}"], &[]),
    ("alacritty", "Alacritty", &["--working-directory", "{}"], &["-e"]),
    ("xfce4-terminal", "Xfce Terminal", &["--working-directory={}"], &["-x"]),
    ("wezterm", "WezTerm", &["start", "--cwd", "{}"], &["--"]),
    ("x-terminal-emulator", "Terminal", &[], &["-e"]),
];
pub fn terminals() -> Vec<(&'static str, &'static str)> {
    TERMINALS.iter().filter(|t| glib::find_program_in_path(t.0).is_some()).map(|t| (t.0, t.1)).collect()
}
pub fn terminal(dir: &Path, want: &str) -> bool {
    terminal_with(dir, want, None)
}
/// Runs a text for the shell in a terminal.
pub fn terminal_run(dir: &Path, want: &str, text: &std::ffi::OsStr) -> bool {
    terminal_with(dir, want, Some(text))
}
fn terminal_with(dir: &Path, want: &str, text: Option<&std::ffi::OsStr>) -> bool {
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
    if let Some(s) = text {
        c.args(t.3).args(["sh", "-c"]).arg(s);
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

#[cfg(test)]
mod tests {
    #[test]
    fn types_by_name() {
        for (n, t) in [("a.png", "image/png"), ("a.jpg", "image/jpeg"), ("a.pdf", "application/pdf"), ("א.txt", "text/plain"), ("a.zip", "application/zip")] {
            assert_eq!(super::type_of_name(n), t);
        }
    }
}
