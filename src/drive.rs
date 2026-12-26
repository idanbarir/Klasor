//! Formatting a drive that is plugged in. The work is done by udisks, the
//! service that the desktop has for drives; it also decides who may.
//!
//! Everything on the whole drive goes, so before it: only drives that can be
//! unplugged, never one that the system or the home folder is on, two
//! questions, and the drive is looked up again just before it happens.

use crate::i18n::{tr, trn};
use crate::ui::*;
use crate::window::Win;
use crate::{format, system, work};
use gtk::prelude::*;
use gtk::{gio, glib};
use glib::variant::{ObjectPath, Variant};
use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

const NAME: &str = "org.freedesktop.UDisks2";
const ROOT: &str = "/org/freedesktop/UDisks2";

/// What a drive can be made ready for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Exfat,
    Fat,
    Ext4,
}
impl Kind {
    const ALL: [Kind; 3] = [Kind::Exfat, Kind::Fat, Kind::Ext4];
    /// As udisks calls it.
    fn id(self) -> &'static str {
        match self { Kind::Exfat => "exfat", Kind::Fat => "vfat", Kind::Ext4 => "ext4" }
    }
    fn texts(self) -> (&'static str, &'static str) {
        match self {
            Kind::Exfat => ("fm_exfat", "fm_exfat_note"),
            Kind::Fat => ("fm_fat", "fm_fat_note"),
            Kind::Ext4 => ("fm_ext4", "fm_ext4_note"),
        }
    }
    /// Can a drive of this kind have this name?
    fn takes(self, name: &str) -> bool {
        let fine = !name.chars().any(|c| c.is_control() || "\"*/:<>?\\|".contains(c));
        fine && match self {
            Kind::Exfat => name.encode_utf16().count() <= 11,
            Kind::Fat => name.len() <= 11 && name.chars().all(|c| c.is_ascii_alphanumeric() || " _-".contains(c)),
            Kind::Ext4 => name.len() <= 16,
        }
    }
}

/// An object of udisks: its address, and the properties of each of its faces.
struct Thing {
    path: String,
    faces: HashMap<String, HashMap<String, Variant>>,
}
impl Thing {
    fn get(&self, face: &str, key: &str) -> Option<&Variant> {
        self.faces.get(face)?.get(key)
    }
    fn is(&self, face: &str, key: &str) -> bool {
        self.get(face, key).and_then(|v| v.get()).unwrap_or(false)
    }
    fn num(&self, face: &str, key: &str) -> u64 {
        self.get(face, key).and_then(|v| v.get()).unwrap_or(0)
    }
    fn text(&self, face: &str, key: &str) -> String {
        self.get(face, key).and_then(|v| v.str()).unwrap_or("").trim().to_string()
    }
    /// Names of devices and folders come as bytes that end in a zero.
    fn file(&self, face: &str, key: &str) -> String {
        self.get(face, key).map(bytes).unwrap_or_default()
    }
    fn mounts(&self) -> Vec<PathBuf> {
        self.get("Filesystem", "MountPoints").map(|v| v.iter().map(|m| bytes(&m).into()).collect()).unwrap_or_default()
    }
}
fn bytes(v: &Variant) -> String {
    let b: Vec<u8> = v.get().unwrap_or_default();
    String::from_utf8_lossy(b.strip_suffix(&[0]).unwrap_or(&b)).into_owned()
}
/// Reads a{sv} or a{oa{sa{sv}}}, one level at a time.
fn dict(v: &Variant) -> impl Iterator<Item = (String, Variant)> + '_ {
    v.iter().filter_map(|e| {
        let x = e.child_value(1);
        // values come wrapped, except where the level below is a dictionary
        let x = if x.type_() == glib::VariantTy::VARIANT { x.as_variant()? } else { x };
        Some((e.child_value(0).str()?.to_string(), x))
    })
}
fn things(answer: &Variant) -> Vec<Thing> {
    dict(&answer.child_value(0)).map(|(path, f)| Thing {
        path,
        faces: dict(&f).map(|(n, p)| (n.rsplit('.').next().unwrap_or("").to_string(), dict(&p).collect())).collect(),
    }).collect()
}

#[derive(Clone, Debug, PartialEq)]
struct Part {
    name: String,
    size: u64,
    /// The object, and where it is open.
    path: String,
    mounts: Vec<PathBuf>,
}
/// A drive that may be formatted.
#[derive(Clone, Debug, PartialEq)]
struct Drive {
    /// The object for the drive as a whole.
    path: String,
    /// Tells it from another one that came in its place.
    id: (String, String),
    name: String,
    size: u64,
    parts: Vec<Part>,
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum No {
    System,
    Locked,
    Used,
    Gone,
}
/// The drive that the device `dev` is on, unless there is a reason to leave it
/// alone. `own` are the devices that the system and the home folder are on.
fn find(all: &[Thing], dev: &str, own: &[u64]) -> Result<Drive, No> {
    let one = all.iter().find(|t| t.file("Block", "Device") == dev || t.file("Block", "PreferredDevice") == dev).ok_or(No::Gone)?;
    let id = one.text("Block", "Drive");
    let drive = all.iter().find(|t| t.path == id && t.faces.contains_key("Drive")).ok_or(No::System)?;
    let outside = drive.is("Drive", "Removable") || drive.is("Drive", "MediaRemovable") || matches!(&*drive.text("Drive", "ConnectionBus"), "usb" | "sdio" | "ieee1394");
    if !outside || drive.is("Drive", "Optical") {
        return Err(No::System);
    }
    let family: Vec<&Thing> = all.iter().filter(|t| t.text("Block", "Drive") == id).collect();
    let [whole] = family.iter().filter(|t| !t.faces.contains_key("Partition")).collect::<Vec<_>>()[..] else { return Err(No::System) };
    for t in &family {
        if t.is("Block", "HintSystem") || own.contains(&t.num("Block", "DeviceNumber")) || t.is("Swapspace", "Active") {
            return Err(No::System);
        }
        // the desktop opens drives here; what is elsewhere, someone put there for a reason
        if t.mounts().iter().any(|m| !m.starts_with("/media") && !m.starts_with("/run/media")) {
            return Err(No::System);
        }
    }
    // an encrypted part that is open, or a part that is a piece of something larger
    if all.iter().any(|t| family.iter().any(|f| f.path == t.text("Block", "CryptoBackingDevice"))) || family.iter().any(|t| matches!(&*t.text("Block", "IdType"), "LVM2_member" | "linux_raid_member" | "zfs_member")) {
        return Err(No::Used);
    }
    if whole.is("Block", "ReadOnly") {
        return Err(No::Locked);
    }
    let size = whole.num("Block", "Size");
    if size < 8 << 20 {
        return Err(No::Gone);
    }
    let parts = family.iter().filter(|t| t.faces.contains_key("Filesystem") || t.faces.contains_key("Partition") && !t.is("Partition", "IsContainer"));
    Ok(Drive {
        path: whole.path.clone(),
        id: (id, drive.text("Drive", "Serial")),
        name: [drive.text("Drive", "Vendor"), drive.text("Drive", "Model")].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join(" "),
        size,
        parts: parts.map(|t| Part { name: t.text("Block", "IdLabel"), size: t.num("Block", "Size"), path: t.path.clone(), mounts: t.mounts() }).collect(),
    })
}
/// The numbers of the devices that nothing may happen to.
fn own() -> Vec<u64> {
    use std::os::unix::fs::MetadataExt;
    let home = glib::home_dir();
    ["/", "/usr", "/boot", "/boot/efi", "/var", "/home"].iter().map(Path::new).chain([&*home]).filter_map(|p| Some(p.metadata().ok()?.dev())).collect()
}

async fn call(path: &str, face: &str, what: &str, with: Option<Variant>) -> Result<Variant, glib::Error> {
    let bus = gio::bus_get_future(gio::BusType::System).await?;
    let face = if face.contains('.') { face.into() } else { format!("{NAME}.{face}") };
    // a large drive takes its time, and so does someone who looks for a password
    bus.call_future(Some(NAME), path, &face, what, with.as_ref(), None, gio::DBusCallFlags::ALLOW_INTERACTIVE_AUTHORIZATION, i32::MAX).await
}
async fn look(dev: &str) -> Result<Drive, No> {
    let all = call(ROOT, "org.freedesktop.DBus.ObjectManager", "GetManagedObjects", None).await.map_err(|_| No::Gone)?;
    find(&things(&all), dev, &own())
}
fn none() -> Variant {
    glib::VariantDict::new(None).end()
}
/// Gives the drive a new table with one part, and that a new file system.
async fn make(whole: &str, size: u64, kind: Kind, name: &str) -> Result<String, glib::Error> {
    // the old kind of table is what everything can read, up to its limit
    let table = if size < 2 << 40 { "dos" } else { "gpt" };
    call(whole, "Block", "Format", Some(Variant::tuple_from_iter([table.to_variant(), none()]))).await?;
    let how = glib::VariantDict::new(None);
    how.insert("update-partition-type", true);
    if !name.is_empty() {
        how.insert("label", name);
    }
    if kind == Kind::Ext4 {
        how.insert("take-ownership", true);
    }
    let how = how.end();
    let with = || Variant::tuple_from_iter([(1u64 << 20).to_variant(), 0u64.to_variant(), "".to_variant(), "".to_variant(), none(), kind.id().to_variant(), how.clone()]);
    let mut r = call(whole, "PartitionTable", "CreatePartitionAndFormat", Some(with())).await;
    if r.is_err() {
        // the system may still be looking at the new table
        glib::timeout_future_seconds(2).await;
        call(whole, "Block", "Format", Some(Variant::tuple_from_iter([table.to_variant(), none()]))).await?;
        r = call(whole, "PartitionTable", "CreatePartitionAndFormat", Some(with())).await;
    }
    Ok(r?.child_value(0).get::<ObjectPath>().map(|p| p.as_str().to_string()).unwrap_or_default())
}

/// The device behind an open drive or one that is not open yet, if it is one
/// that can be unplugged.
pub fn device(path: Option<&Path>, volume: Option<&gio::Volume>) -> Option<String> {
    let v = volume.cloned().or_else(|| system::mount_at(path?)?.volume())?;
    v.drive().filter(|d| d.is_removable())?;
    Some(v.identifier("unix-device")?.into())
}
fn refuse(w: &Rc<Win>, no: No) {
    let d = Dialog::ask(&w.window, tr("fm_no"), tr(match no {
        No::System => "fm_no_system",
        No::Locked => "fm_no_locked",
        No::Used => "fm_no_used",
        No::Gone => "fm_no_gone",
    }));
    d.go(tr("close"), || {});
    d.window.present();
}
/// The first question: what it is, what is on it, and what it should become.
pub fn ask(w: &Rc<Win>, dev: String, name: String) {
    if work::busy() {
        return w.toast(tr("busy"));
    }
    let w = w.clone();
    glib::spawn_future_local(async move {
        let drive = match look(&dev).await {
            Ok(d) => d,
            Err(no) => return refuse(&w, no),
        };
        // not every system has the tools for every kind
        let mut can = vec![];
        for k in Kind::ALL {
            let r = call(&format!("{ROOT}/Manager"), "Manager", "CanFormat", Some((k.id(),).to_variant())).await;
            can.push(r.ok().is_some_and(|r| r.child_value(0).child_value(0).get() == Some(true)));
        }
        choose(&w, dev, name, drive, can);
    });
}
fn choose(w: &Rc<Win>, dev: String, name: String, drive: Drive, can: Vec<bool>) {
    let d = Dialog::new(&w.window, &trn("fm_title", format::isolate(&name)), 500);
    let what = if drive.name.is_empty() { name.clone() } else { drive.name.clone() };
    d.body.append(&css(wrap_label(&format!("{}, {}", format::isolate(&what), format::isolate(&format::size(drive.size)))), "bold"));
    let there: Vec<String> = drive.parts.iter().map(|p| format!("{} ({})", if p.name.is_empty() { tr("fm_unnamed").into() } else { format::isolate(&p.name) }, format::isolate(&format::size(p.size)))).collect();
    if !there.is_empty() {
        d.body.append(&wrap_label(&trn("fm_there", there.join(", "))));
    }
    d.body.append(&css(wrap_label(tr("fm_all")), "warn"));
    let head = |t: &str| {
        let l = css(label(tr(t)), "bold");
        l.set_margin_top(12);
        d.body.append(&l);
    };
    head("fm_for");
    let kind = Rc::new(Cell::new(None));
    let mut picks: Vec<gtk::CheckButton> = vec![];
    for (k, can) in Kind::ALL.into_iter().zip(&can) {
        let (t, note) = k.texts();
        let c = gtk::CheckButton::with_label(tr(t));
        c.set_group(picks.first());
        c.set_sensitive(*can);
        d.body.append(&c);
        let n = css(wrap_label(&if *can { tr(note).into() } else { trn("fm_missing", if k == Kind::Exfat { "exfatprogs" } else if k == Kind::Fat { "dosfstools" } else { "e2fsprogs" }) }), "dim small");
        n.set_margin_start(28);
        d.body.append(&n);
        if *can && kind.get().is_none() {
            kind.set(Some(k));
            c.set_active(true);
        }
        picks.push(c);
    }
    head("fm_name");
    let e = gtk::Entry::new();
    describe(&e, tr("fm_name"));
    let now = drive.parts.iter().find(|p| p.size > drive.size / 2).map(|p| p.name.clone()).unwrap_or_default();
    e.set_text(&now);
    d.body.append(&field(&e));
    let bad = css(wrap_label(""), "dim small");
    d.body.append(&bad);
    // Enter keeps everything as it is
    d.go(tr("cancel"), || {});
    let (w2, e2, k2) = (w.clone(), e.clone(), kind.clone());
    let go = d.button(tr("fm_next"), "bad", move || {
        if let Some(k) = k2.get() {
            sure(&w2, dev.clone(), name.clone(), drive.clone(), k, e2.text().trim().to_string());
        }
    });
    let check = {
        let (kind, e) = (kind.clone(), e.clone());
        Rc::new(move || {
            let ok = kind.get().is_some_and(|k| k.takes(e.text().trim()));
            go.set_sensitive(ok);
            bad.set_text(if ok { "" } else { tr(if kind.get() == Some(Kind::Fat) { "fm_name_fat" } else { "fm_name_bad" }) });
        })
    };
    for (k, c) in Kind::ALL.into_iter().zip(picks) {
        let (kind, check) = (kind.clone(), check.clone());
        c.connect_toggled(move |c| if c.is_active() { kind.set(Some(k)); check() });
    }
    check();
    e.connect_changed(move |_| check());
    d.window.present();
}
/// The second one: its name has to be typed.
fn sure(w: &Rc<Win>, dev: String, name: String, drive: Drive, kind: Kind, label: String) {
    let d = Dialog::ask(&w.window, &trn("fm_title", format::isolate(&name)), &trn("fm_type", format::isolate(&name)));
    let e = gtk::Entry::new();
    describe(&e, tr("fm_name"));
    d.body.append(&field(&e));
    d.body.append(&css(wrap_label(tr("fm_all")), "warn"));
    d.go(tr("cancel"), || {});
    let (w, n) = (w.clone(), name.clone());
    let b = d.button(tr("fm_go"), "bad", move || work_on(&w, dev.clone(), n.clone(), drive.clone(), kind, label.clone()));
    b.set_sensitive(false);
    e.connect_changed(move |e| b.set_sensitive(e.text().trim() == name.trim()));
    d.window.present();
    e.grab_focus();
}
fn work_on(w: &Rc<Win>, dev: String, name: String, was: Drive, kind: Kind, label: String) {
    // no copy may have started meanwhile
    if work::busy() {
        return w.toast(tr("busy"));
    }
    let d = Dialog::new(&w.window, tr("fm_busy"), 420);
    let h = hbox(12);
    let s = gtk::Spinner::new();
    s.start();
    h.append(&s);
    h.append(&wrap_label(&trn("fm_wait", format::isolate(&name))));
    d.body.append(&h);
    let done = Rc::new(Cell::new(false));
    let x = done.clone();
    d.window.connect_close_request(move |_| if x.get() { glib::Propagation::Proceed } else { glib::Propagation::Stop });
    d.window.present();
    let w = w.clone();
    glib::spawn_future_local(async move {
        let r = run(&dev, &was, kind, &label).await;
        done.set(true);
        d.window.close();
        crate::windows().iter().for_each(|w| w.side_changed());
        match r {
            Ok(at) => {
                w.toast(&trn("fm_done", format::isolate(if label.is_empty() { &name } else { &label })));
                if let Some(p) = at {
                    w.go(&p);
                }
            }
            Err(End::No(no)) => refuse(&w, no),
            Err(End::Before(e)) => fail(&w, "fm_kept", &e),
            Err(End::Middle(e)) => fail(&w, "fm_broken", &e),
        }
    });
}
fn fail(w: &Rc<Win>, what: &str, e: &glib::Error) {
    let mut e = e.clone();
    gio::DBusError::strip_remote_error(&mut e);
    let d = Dialog::ask(&w.window, tr("fm_failed"), &format!("{}\n\n{}", tr(what), format::ltr(e.message())));
    d.go(tr("close"), || {});
    d.window.present();
}
enum End {
    No(No),
    /// Nothing was erased yet.
    Before(glib::Error),
    Middle(glib::Error),
}
async fn run(dev: &str, was: &Drive, kind: Kind, label: &str) -> Result<Option<PathBuf>, End> {
    // the same drive as in the questions, with the same things on it?
    let same = |d: &Drive| d.path == was.path && d.id == was.id && d.size == was.size && d.parts.iter().map(|p| (&p.path, &p.name, p.size)).eq(was.parts.iter().map(|p| (&p.path, &p.name, p.size)));
    let d = look(dev).await.map_err(End::No)?;
    if !same(&d) {
        return Err(End::No(No::Gone));
    }
    for p in d.parts.iter().filter(|p| !p.mounts.is_empty()) {
        for m in &p.mounts {
            crate::windows().iter().for_each(|w| w.leave(m));
        }
        for _ in &p.mounts {
            call(&p.path, "Filesystem", "Unmount", Some(Variant::tuple_from_iter([none()]))).await.map_err(End::Before)?;
        }
    }
    let new = make(&d.path, d.size, kind, label).await.map_err(End::Middle)?;
    // the desktop may be quicker, and then says no
    let at = call(&new, "Filesystem", "Mount", Some(Variant::tuple_from_iter([none()]))).await;
    Ok(at.ok().and_then(|v| Some(PathBuf::from(v.child_value(0).str()?))))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn thing(path: &str, faces: &[(&str, &[(&str, Variant)])]) -> Thing {
        Thing { path: path.into(), faces: faces.iter().map(|(f, p)| (f.to_string(), p.iter().map(|(k, v)| (k.to_string(), v.clone())).collect())).collect() }
    }
    fn raw(s: &str) -> Variant {
        [s.as_bytes(), &[0]].concat().to_variant()
    }
    fn at(s: &str) -> Variant {
        ObjectPath::try_from(s).unwrap().to_variant()
    }
    /// A stick with one part, open at `mount`, as udisks tells of it.
    fn stick(mount: &str) -> Vec<Thing> {
        let block = |dev: &str, n: u64| vec![("Device", raw(dev)), ("Drive", at("/d/stick")), ("Size", (8u64 << 30).to_variant()), ("DeviceNumber", n.to_variant()), ("HintSystem", false.to_variant()), ("IdLabel", "PHOTOS".to_variant())];
        vec![
            thing("/d/stick", &[("Drive", &[("Removable", true.to_variant()), ("ConnectionBus", "usb".to_variant()), ("Vendor", "Acme".to_variant()), ("Model", "Stick".to_variant()), ("Serial", "1".to_variant())])]),
            thing("/b/sdx", &[("Block", &block("/dev/sdx", 10)), ("PartitionTable", &[])]),
            thing("/b/sdx1", &[("Block", &block("/dev/sdx1", 11)), ("Partition", &[]), ("Filesystem", &[("MountPoints", vec![[mount.as_bytes(), &[0]].concat()].to_variant())])]),
        ]
    }
    fn with(mut v: Vec<Thing>, i: usize, face: &str, key: &str, x: Variant) -> Vec<Thing> {
        v[i].faces.entry(face.into()).or_default().insert(key.into(), x);
        v
    }
    #[test]
    fn only_what_can_be_unplugged() {
        let s = || stick("/media/me/PHOTOS");
        let d = find(&s(), "/dev/sdx1", &[1]).unwrap();
        assert_eq!((&*d.path, &*d.name, d.parts.len()), ("/b/sdx", "Acme Stick", 1));
        assert_eq!(d.parts[0].mounts, [Path::new("/media/me/PHOTOS")]);
        let no = |v: Vec<Thing>| find(&v, "/dev/sdx1", &[1]).unwrap_err();
        assert_eq!(find(&s(), "/dev/sdy1", &[]).unwrap_err(), No::Gone);
        // the system runs from this stick
        for m in ["/", "/home", "/boot/efi", "/mnt/backup"] {
            assert_eq!(no(stick(m)), No::System, "{m}");
        }
        assert_eq!(find(&s(), "/dev/sdx1", &[11]).unwrap_err(), No::System);
        assert_eq!(no(with(s(), 1, "Block", "HintSystem", true.to_variant())), No::System);
        assert_eq!(no(with(s(), 2, "Swapspace", "Active", true.to_variant())), No::System);
        // a disk inside the computer
        let inside = with(with(s(), 0, "Drive", "Removable", false.to_variant()), 0, "Drive", "ConnectionBus", "".to_variant());
        assert_eq!(no(inside), No::System);
        assert_eq!(no(with(s(), 2, "Block", "Drive", at("/"))), No::System);
        assert_eq!(no(with(s(), 0, "Drive", "Optical", true.to_variant())), No::System);
        assert_eq!(no(with(s(), 1, "Block", "ReadOnly", true.to_variant())), No::Locked);
        // an encrypted part that is open somewhere
        let mut v = s();
        v.push(thing("/b/dm0", &[("Block", &[("CryptoBackingDevice", at("/b/sdx1")), ("Drive", at("/"))])]));
        assert_eq!(no(v), No::Used);
    }
    #[test]
    fn names_that_fit() {
        assert!(Kind::Exfat.takes("גיבוי") && Kind::Exfat.takes("") && !Kind::Exfat.takes("twelve chars") && !Kind::Exfat.takes("a/b"));
        assert!(Kind::Fat.takes("BACKUP 1") && !Kind::Fat.takes("גיבוי"));
        assert!(Kind::Ext4.takes("גיבוי ב") && !Kind::Ext4.takes("גיבוי של התמונות"));
    }
    /// Really formats: only with a loop device named in KLASOR_TEST_BLOCK.
    #[test]
    #[ignore]
    fn formats_a_loop_device() {
        let Ok(dev) = std::env::var("KLASOR_TEST_BLOCK") else { return };
        assert!(dev.starts_with("loop"));
        let path = format!("{ROOT}/block_devices/{dev}");
        glib::MainContext::default().block_on(async {
            assert!(matches!(look(&format!("/dev/{dev}")).await, Err(No::System)), "not a drive that can be unplugged");
            for (k, n) in [(Kind::Exfat, "גיבוי"), (Kind::Fat, "BACKUP 1"), (Kind::Ext4, "גיבוי ב")] {
                let new = make(&path, 600 << 20, k, n).await.unwrap_or_else(|e| panic!("{k:?}: {e}"));
                let all = things(&call(ROOT, "org.freedesktop.DBus.ObjectManager", "GetManagedObjects", None).await.unwrap());
                let t = all.iter().find(|t| t.path == new).unwrap();
                assert_eq!((t.text("Block", "IdType"), t.text("Block", "IdLabel")), (k.id().to_string(), n.to_string()));
                println!("{k:?} {} {}", t.text("Partition", "Type"), t.num("Block", "Size"));
                // the kernel of a test machine may not know them all
                match call(&new, "Filesystem", "Mount", Some(Variant::tuple_from_iter([none()]))).await {
                    Ok(m) => {
                        println!("{m}");
                        call(&new, "Filesystem", "Unmount", Some(Variant::tuple_from_iter([none()]))).await.unwrap();
                    }
                    Err(e) => println!("{e}"),
                }
            }
        });
    }
}
