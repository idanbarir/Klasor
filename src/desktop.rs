//! Klasor's place in the desktop: which folders, "show in folder" links and
//! file windows of other apps lead to it. All of it is written only when the
//! user switches it on, only inside the home folder, and taken back when
//! switched off. If Klasor is ever removed, everything falls back by itself.

use crate::config;
use gtk::prelude::*;
use gtk::{gio, glib};
use std::io;
use std::path::{Path, PathBuf};

const DESKTOP: &str = "io.github.idanbarir.Klasor.desktop";
const FOLDER: &str = "inode/directory";
const CHOOSER: &str = "org.freedesktop.impl.portal.FileChooser";
const MARK: &str = "# Written by Klasor (Settings, Other apps)";

fn put(p: &Path, s: &str) -> io::Result<()> {
    std::fs::create_dir_all(p.parent().unwrap())?;
    let tmp = p.with_extension("klasor-tmp");
    std::fs::write(&tmp, s)?;
    std::fs::rename(&tmp, p)
}
/// Removes a file only if Klasor wrote it.
fn take_back(p: &Path) -> io::Result<()> {
    match std::fs::read_to_string(p) {
        Ok(s) if s.contains(MARK) => std::fs::remove_file(p),
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}
fn exe() -> String {
    let p = PathBuf::from("/usr/bin/klasor");
    if p.exists() { p } else { std::env::current_exe().unwrap_or(p) }.to_string_lossy().into_owned()
}
/// A path that means the same in a shell and in a .desktop file.
fn plain(x: &str) -> bool {
    x.starts_with('/') && x.chars().all(|c| c.is_alphanumeric() || "/._+-".contains(c))
}
fn run(cmd: &[&str]) {
    let a: Vec<&std::ffi::OsStr> = cmd.iter().map(|s| s.as_ref()).collect();
    let _ = gio::Subprocess::newv(&a, gio::SubprocessFlags::STDOUT_SILENCE | gio::SubprocessFlags::STDERR_SILENCE);
}

// ---- the icon ----

const ICON_MARK: &str = "<!-- Written by Klasor (Settings, icon) -->";
/// Shows Klasor with another icon. The desktop prefers one in the home folder
/// to the one of the same name that was installed.
pub fn icon(v: &str) -> io::Result<()> {
    icon_at(&glib::user_data_dir().join("icons/hicolor/scalable/apps/io.github.idanbarir.Klasor.svg"), v)
}
fn icon_at(p: &Path, v: &str) -> io::Result<()> {
    let ours = match std::fs::read_to_string(p) {
        Ok(s) => s.contains(ICON_MARK),
        Err(e) if e.kind() == io::ErrorKind::NotFound => true,
        Err(e) => return Err(e),
    };
    // one that the user put there stays
    if !ours {
        return Err(io::Error::other(p.to_string_lossy()));
    }
    match crate::icons::app_svg(v) {
        Some(s) => put(p, &format!("{s}\n{ICON_MARK}\n"))?,
        None if p.exists() => std::fs::remove_file(p)?,
        None => return Ok(()),
    }
    // the desktop looks again when the folder of the icons is newer
    if let Some(d) = p.ancestors().nth(3) {
        let _ = std::fs::File::open(d).and_then(|f| f.set_modified(std::time::SystemTime::now()));
    }
    Ok(())
}

// ---- folders and "show in folder" ----

fn bus_file() -> PathBuf {
    glib::user_data_dir().join("dbus-1/services/org.freedesktop.FileManager1.service")
}
fn login_file() -> PathBuf {
    glib::user_config_dir().join("autostart/io.github.idanbarir.Klasor.Service.desktop")
}
fn default_id() -> Option<String> {
    gio::AppInfo::default_for_type(FOLDER, false)?.id().map(|i| i.to_string())
}
pub fn folders_on() -> bool {
    default_id().as_deref() == Some(DESKTOP) && bus_file().exists()
}
pub fn folders(on: bool) -> Result<(), String> {
    let find = |id: &str| gio::AppInfo::all().into_iter().find(|a| a.id().as_deref() == Some(id));
    let io = |e: io::Error| e.to_string();
    if on {
        if let Some(id) = default_id().filter(|i| i != DESKTOP) {
            config::set(|c| c.files_before = Some(id));
        }
        find(DESKTOP).ok_or("klasor.desktop?")?.set_as_default_for_type(FOLDER).map_err(|e| e.to_string())?;
        let x = exe();
        // it goes into files with three ways of quoting: better none at all
        if !plain(&x) {
            return Err(crate::i18n::trn("ap_path", &x));
        }
        // without Klasor the link goes where it went before
        put(&bus_file(), &format!("{MARK}\n[D-BUS Service]\nName=org.freedesktop.FileManager1\nExec=/bin/sh -c \"test -x '{x}' && exec '{x}' --service; exec nautilus --gapplication-service\"\n")).map_err(io)?;
        put(&login_file(), &format!("{MARK}\n[Desktop Entry]\nType=Application\nName=Klasor\nExec={x} --service\nTryExec={x}\nIcon=io.github.idanbarir.Klasor\nNoDisplay=true\nX-GNOME-Autostart-enabled=true\n")).map_err(io)?;
        run(&["gdbus", "call", "--session", "-d", "org.freedesktop.DBus", "-o", "/org/freedesktop/DBus", "-m", "org.freedesktop.DBus.ReloadConfig"]);
        run(&[&x, "--service"]);
    } else {
        take_back(&bus_file()).map_err(io)?;
        take_back(&login_file()).map_err(io)?;
        let old = config::get(|c| c.files_before.clone()).unwrap_or("org.gnome.Nautilus.desktop".into());
        if let Some(a) = find(&old) {
            a.set_as_default_for_type(FOLDER).map_err(|e| e.to_string())?;
        } else {
            gio::AppInfo::reset_type_associations(FOLDER);
        }
        run(&["gdbus", "call", "--session", "-d", "org.freedesktop.DBus", "-o", "/org/freedesktop/DBus", "-m", "org.freedesktop.DBus.ReloadConfig"]);
    }
    Ok(())
}

// ---- the window for opening and saving ----

const SYSTEM: &[&str] = &["/etc/xdg/xdg-desktop-portal", "/etc/xdg-desktop-portal", "/usr/local/share/xdg-desktop-portal", "/usr/share/xdg-desktop-portal"];
fn names() -> Vec<String> {
    let d = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    d.split(':').filter(|d| !d.is_empty()).map(|d| format!("{}-portals.conf", d.to_lowercase())).chain(["portals.conf".into()]).collect()
}
fn own_dir() -> PathBuf {
    glib::user_config_dir().join("xdg-desktop-portal")
}
/// The one file that counts, in the order in which the portal looks.
fn first_in(dir: &Path, names: &[String]) -> Option<PathBuf> {
    names.iter().map(|n| dir.join(n)).find(|p| p.is_file())
}
fn value<'a>(s: &'a str, key: &str) -> Option<&'a str> {
    s.lines().find_map(|l| l.split_once('=').filter(|(k, _)| k.trim() == key).map(|x| x.1.trim()))
}
/// The same settings with Klasor for file windows. It has to stand there
/// alone: with several names, version 1.18 takes the first in its own order.
/// Without Klasor the portal finds the desktop's own window by itself.
fn joined(s: &str) -> String {
    if value(s, CHOOSER) == Some("klasor") {
        return s.into();
    }
    let line = format!("{CHOOSER}=klasor");
    let mut done = false;
    let mut out: Vec<String> = vec![];
    for l in s.lines() {
        if l.split_once('=').is_some_and(|x| x.0.trim() == CHOOSER) {
            out.push(format!("{BEFORE}{l}"));
            out.push(line.clone());
            done = true;
        } else {
            out.push(l.into());
        }
    }
    if !done {
        let at = match out.iter().position(|l| l.trim() == "[preferred]") {
            Some(i) => i + 1,
            None => {
                out.push("[preferred]".into());
                out.len()
            }
        };
        out.insert(at, line);
    }
    out.join("\n") + "\n"
}
const BEFORE: &str = "#before-klasor ";
fn left(s: &str) -> String {
    let own = |l: &&str| l.split_once('=').is_some_and(|(k, v)| k.trim() == CHOOSER && v.trim() == "klasor");
    s.lines().filter(|l| !own(l)).map(|l| l.strip_prefix(BEFORE).unwrap_or(l)).collect::<Vec<_>>().join("\n") + "\n"
}
/// Without any settings the portal goes by the desktop's name; the same
/// order is written out, so that nothing but file windows changes.
fn usual() -> String {
    let desk = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_lowercase();
    let mut v: Vec<(bool, String)> = std::fs::read_dir("/usr/share/xdg-desktop-portal/portals")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|f| {
            let n = f.file_name().to_string_lossy().strip_suffix(".portal")?.to_string();
            let s = std::fs::read_to_string(f.path()).ok()?;
            let here = value(&s, "UseIn").is_some_and(|u| u.to_lowercase().split(';').any(|u| desk.split(':').any(|d| d == u)));
            (n != "klasor").then_some((!here, n))
        })
        .collect();
    v.sort();
    format!("[preferred]\ndefault={}\n", if v.is_empty() { "*".into() } else { v.into_iter().map(|x| x.1).collect::<Vec<_>>().join(";") })
}
pub fn picker_on() -> bool {
    first_in(&own_dir(), &names()).and_then(|p| std::fs::read_to_string(p).ok()).is_some_and(|s| value(&s, CHOOSER).is_some_and(|v| v.split(';').next() == Some("klasor")))
}
/// Whether this copy of Klasor is installed so that the portal can find it.
pub fn picker_ready() -> bool {
    glib::system_data_dirs().iter().any(|d| d.join("xdg-desktop-portal/portals/klasor.portal").exists())
}
pub fn picker(on: bool) -> Result<(), String> {
    let io = |e: io::Error| e.to_string();
    let n = names();
    match (first_in(&own_dir(), &n), on) {
        (Some(p), true) => {
            let s = std::fs::read_to_string(&p).map_err(io)?;
            put(&p, &joined(&s)).map_err(io)?;
        }
        (None, true) => {
            let s = SYSTEM.iter().find_map(|d| first_in(Path::new(d), &n)).and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_else(usual);
            put(&own_dir().join("portals.conf"), &format!("{MARK}\n{}", joined(&s))).map_err(io)?;
        }
        (Some(p), false) => {
            let s = std::fs::read_to_string(&p).map_err(io)?;
            if s.contains(MARK) { std::fs::remove_file(&p).map_err(io)? } else { put(&p, &left(&s)).map_err(io)? }
        }
        (None, false) => {}
    }
    // it reads its settings only when it starts
    run(&["systemctl", "--user", "try-restart", "xdg-desktop-portal.service"]);
    Ok(())
}

// ---- apps that have to be told ----

fn env_file() -> PathBuf {
    glib::user_config_dir().join("environment.d/60-klasor.conf")
}
pub fn more_on() -> bool {
    env_file().exists()
}
pub fn more(on: bool) -> Result<(), String> {
    if on { put(&env_file(), &format!("{MARK}\nGTK_USE_PORTAL=1\n")) } else { take_back(&env_file()) }.map_err(|e| e.to_string())
}

// ---- `klasor --service` ----

const XML: &str = r#"<node><interface name="org.freedesktop.FileManager1">
<method name="ShowFolders"><arg type="as" name="URIs" direction="in"/><arg type="s" name="StartupId" direction="in"/></method>
<method name="ShowItems"><arg type="as" name="URIs" direction="in"/><arg type="s" name="StartupId" direction="in"/></method>
<method name="ShowItemProperties"><arg type="as" name="URIs" direction="in"/><arg type="s" name="StartupId" direction="in"/></method>
</interface></node>"#;

/// Waits for "show in folder" requests and hands them to Klasor. It opens no
/// window and does nothing else. If another file manager holds the name, the
/// bus passes it on when that one ends.
pub fn service() -> glib::ExitCode {
    let main = glib::MainLoop::new(None, false);
    let have = std::rc::Rc::new(std::cell::Cell::new(false));
    let (m, h) = (main.clone(), have.clone());
    let _id = gio::bus_own_name(
        gio::BusType::Session,
        "org.freedesktop.FileManager1",
        gio::BusNameOwnerFlags::REPLACE,
        |c, _| {
            let node = gio::DBusNodeInfo::for_xml(XML).unwrap();
            let r = c
                .register_object("/org/freedesktop/FileManager1", &node.lookup_interface("org.freedesktop.FileManager1").unwrap())
                .method_call(|_, _, _, _, method, v, inv| {
                    let Some((uris, id)) = v.get::<(Vec<String>, String)>() else {
                        return inv.return_dbus_error("org.freedesktop.DBus.Error.InvalidArgs", "(ass)");
                    };
                    inv.return_value(None);
                    let mut a = vec![std::ffi::OsString::from(exe())];
                    match method {
                        "ShowItems" => a.push("--select".into()),
                        "ShowItemProperties" => a.push("--properties".into()),
                        _ => {}
                    }
                    a.extend(uris.into_iter().map(Into::into));
                    let l = gio::SubprocessLauncher::new(gio::SubprocessFlags::NONE);
                    if !id.is_empty() {
                        // lets the window come to the front
                        l.setenv("DESKTOP_STARTUP_ID", &id, true);
                        l.setenv("XDG_ACTIVATION_TOKEN", &id, true);
                    }
                    let a: Vec<&std::ffi::OsStr> = a.iter().map(|x| x.as_os_str()).collect();
                    if let Err(e) = l.spawn(&a) {
                        eprintln!("klasor: {e}");
                    }
                })
                .build();
            if let Err(e) = r {
                eprintln!("klasor: {e}");
            }
        },
        move |_, _| h.set(true),
        move |c, _| {
            // the bus itself is gone, or a newer Klasor took over
            if c.is_none() || have.get() {
                m.quit();
            }
        },
    );
    // one is enough
    let m = main.clone();
    let _one = gio::bus_own_name(gio::BusType::Session, "io.github.idanbarir.Klasor.Service", gio::BusNameOwnerFlags::DO_NOT_QUEUE, |_, _| {}, |_, _| {}, move |_, _| m.quit());
    // switched off in Settings
    let mon = gio::File::for_path(bus_file()).monitor_file(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE).ok();
    if let Some(f) = &mon {
        let m = main.clone();
        f.connect_changed(move |_, _, _, _| {
            if !bus_file().exists() {
                m.quit();
            }
        });
    }
    main.run();
    glib::ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn portal_settings() {
        let zorin = "[preferred]\ndefault=gnome;gtk;\norg.freedesktop.impl.portal.Secret=gnome-keyring;\n";
        let j = joined(zorin);
        assert_eq!(value(&j, CHOOSER), Some("klasor"));
        assert!(j.contains("default=gnome;gtk;") && j.contains("Secret=gnome-keyring;"));
        // twice is the same as once
        assert_eq!(joined(&j), j);
        assert_eq!(left(&j), zorin);
        // the user's own choice comes back
        let own = "[preferred]\ndefault=gtk\norg.freedesktop.impl.portal.FileChooser=kde\n";
        assert_eq!(value(&joined(own), CHOOSER), Some("klasor"));
        assert_eq!(left(&joined(own)), own);
        assert_eq!(value(&joined(""), CHOOSER), Some("klasor"));
    }
    #[test]
    fn plain_paths() {
        assert!(plain("/usr/bin/klasor") && plain("/home/דנה/.local/bin/klasor-0.18"));
        for x in ["klasor", "/a b/klasor", "/a'b/klasor", "/a$b/klasor", "/a%b/klasor", "/a\"b", "/a;b", "/a\nb"] {
            assert!(!plain(x), "{x}");
        }
    }
    #[test]
    fn only_own_files_are_removed() {
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (d.path().join("a"), d.path().join("b"));
        put(&a, &format!("{MARK}\nx")).unwrap();
        put(&b, "someone else's").unwrap();
        take_back(&a).unwrap();
        take_back(&b).unwrap();
        take_back(&d.path().join("none")).unwrap();
        assert!(!a.exists() && b.exists());
    }
    #[test]
    fn the_icon_and_back() {
        let d = std::env::temp_dir().join(format!("klasor-icon-{}", std::process::id()));
        let p = d.join("hicolor/scalable/apps/k.svg");
        let read = || std::fs::read_to_string(&p).unwrap();
        icon_at(&p, "").unwrap();
        assert!(!p.exists(), "the usual icon needs no file");
        for v in ["gray", "petrol", "blue", "plum", "olive", "#986a44"] {
            icon_at(&p, v).unwrap();
            assert!(!read().contains("#6a7cf0") && read().contains("#ffc93c"), "{v}");
        }
        icon_at(&p, "light").unwrap();
        assert!(read().contains("#e4e7ec"));
        icon_at(&p, "").unwrap();
        assert!(!p.exists());
        std::fs::write(&p, "<svg/>").unwrap();
        assert!(icon_at(&p, "blue").is_err() && icon_at(&p, "").is_err());
        assert_eq!(read(), "<svg/>", "an icon of the user's own stays");
        std::fs::remove_dir_all(d).unwrap();
    }
}
