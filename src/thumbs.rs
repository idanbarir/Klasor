//! Picture previews. An existing preview from the shared desktop cache is
//! used when it is fresh; otherwise one is made and kept in memory only.

use crate::files::Entry;
use crate::format;
use gtk::gdk_pixbuf::Pixbuf;
use gtk::{gdk, glib};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const KEEP: usize = 400;
type Key = (PathBuf, i64, i32);
#[derive(Default)]
struct Cache {
    map: HashMap<Key, (gdk::Texture, u64)>,
    tick: u64,
}
thread_local!(static MEM: RefCell<Cache> = RefCell::default());

pub fn wanted(e: &Entry) -> bool {
    !e.is_dir && e.size > 0 && !e.path.parent().is_some_and(|p| crate::pack::split(p).is_some()) && matches!(format::kind(&e.ext()).key, "k_image" | "k_video" | "k_pdf") && !matches!(e.ext().as_str(), "psd" | "xcf")
}
pub fn ready(e: &Entry, px: i32) -> Option<gdk::Texture> {
    MEM.with_borrow_mut(|m| {
        m.tick += 1;
        let t = m.tick;
        let x = m.map.get_mut(&(e.path.clone(), e.mtime, bucket(px)))?;
        x.1 = t;
        Some(x.0.clone())
    })
}
fn bucket(px: i32) -> i32 {
    [64, 128, 256, 512].into_iter().find(|b| px <= *b).unwrap_or(1024)
}
pub async fn get(e: &Entry, px: i32) -> Option<gdk::Texture> {
    let (p, ext, size, mtime, b) = (e.path.clone(), e.ext(), e.size, e.mtime, bucket(px));
    let (w, h, rs, alpha, bytes) = crate::pool::run(move || make(&p, &ext, size, mtime, b)).await??;
    let t = texture(w, h, rs, alpha, &bytes);
    MEM.with_borrow_mut(|m| {
        m.tick += 1;
        if m.map.len() >= KEEP {
            let mut a: Vec<u64> = m.map.values().map(|v| v.1).collect();
            a.sort_unstable();
            let cut = a[KEEP / 4];
            m.map.retain(|_, v| v.1 > cut);
        }
        m.map.insert((e.path.clone(), mtime, b), (t.clone(), m.tick));
    });
    Some(t)
}
type Raw = (i32, i32, usize, bool, glib::Bytes);
fn make(p: &Path, ext: &str, size: u64, mtime: i64, px: i32) -> Option<Raw> {
    shared(p, mtime, px).map(raw).or_else(|| picture(p, ext, size, px))
}
fn raw(b: Pixbuf) -> Raw {
    (b.width(), b.height(), b.rowstride() as usize, b.has_alpha(), b.read_pixel_bytes())
}
fn picture(p: &Path, ext: &str, size: u64, px: i32) -> Option<Raw> {
    if format::kind(ext).key != "k_image" || size > 80 << 20 {
        return None;
    }
    let (_, w, h) = Pixbuf::file_info(p)?;
    // a tiny file can claim to be gigantic; svg has no pixels of its own
    if ext != "svg" && w as i64 * h as i64 > 200_000_000 {
        return None;
    }
    let k = if ext == "svg" { px } else { px.min(w.max(h)) };
    let b = Pixbuf::from_file_at_scale(p, k, k, true).ok()?;
    Some(raw(b.apply_embedded_orientation().unwrap_or(b)))
}
/// A picture as large as the screen can show, for looking at one at a time.
pub async fn large(e: &Entry) -> Option<gdk::Texture> {
    let (p, ext, size) = (e.path.clone(), e.ext(), e.size);
    let (w, h, rs, alpha, bytes) = crate::pool::run(move || picture(&p, &ext, size, 2600)).await??;
    Some(texture(w, h, rs, alpha, &bytes))
}
/// The picture on the cover of an album, from inside the sound file.
pub async fn cover(e: &Entry, px: i32) -> Option<gdk::Texture> {
    let p = e.path.clone();
    let (w, h, rs, alpha, bytes) = crate::pool::run(move || {
        let s = gtk::gio::MemoryInputStream::from_bytes(&glib::Bytes::from_owned(crate::shot::cover(&p)?));
        Pixbuf::from_stream_at_scale(&s, px, px, true, None::<&gtk::gio::Cancellable>).ok().map(raw)
    })
    .await??;
    Some(texture(w, h, rs, alpha, &bytes))
}
fn texture(w: i32, h: i32, rs: usize, alpha: bool, b: &glib::Bytes) -> gdk::Texture {
    let f = if alpha { gdk::MemoryFormat::R8g8b8a8 } else { gdk::MemoryFormat::R8g8b8 };
    glib::object::Cast::upcast(gdk::MemoryTexture::new(w, h, f, b, rs))
}
fn shared(p: &Path, mtime: i64, px: i32) -> Option<Pixbuf> {
    let uri = glib::filename_to_uri(p, None).ok()?;
    let name = format!("{}.png", glib::compute_checksum_for_string(glib::ChecksumType::Md5, uri.as_str())?);
    let dir = glib::user_cache_dir().join("thumbnails");
    ["normal", "large", "x-large", "xx-large"].iter().zip([128, 256, 512, 1024]).filter(|(_, s)| *s >= px).find_map(|(d, _)| {
        let f = dir.join(d).join(&name);
        let b = f.exists().then(|| Pixbuf::from_file(f).ok())??;
        (b.option("tEXt::Thumb::MTime")?.parse::<i64>().ok()? == mtime).then_some(b)
    })
}
