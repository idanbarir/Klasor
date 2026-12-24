//! Pages of a PDF as pictures. Poppler's own small programs draw them, in a
//! process apart: a damaged document can bring only that process down.

use gtk::{gdk, glib};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};

const MAX_PAGES: usize = 1000;

fn run(name: &str, args: &[String], p: &Path) -> Option<Vec<u8>> {
    done(command(name, args, p))
}
fn command(name: &str, args: &[String], p: &Path) -> Command {
    let mut c = Command::new("timeout");
    c.arg("25").arg(name).args(args).arg(p).env("LC_ALL", "C.UTF-8").stdin(Stdio::null()).stderr(Stdio::null());
    // SAFETY: only async-signal-safe calls between fork and exec.
    unsafe {
        c.pre_exec(|| {
            // a hostile page must not eat the computer's memory
            let l = libc::rlimit { rlim_cur: 2 << 30, rlim_max: 2 << 30 };
            libc::setrlimit(libc::RLIMIT_AS, &l);
            libc::nice(5);
            Ok(())
        });
    }
    c
}
fn done(mut c: Command) -> Option<Vec<u8>> {
    let o = c.output().ok()?;
    (o.status.success() && !o.stdout.is_empty()).then_some(o.stdout)
}
/// The words of all pages, with a form feed after each page.
pub fn text(p: &Path) -> Option<String> {
    let mut c = command("pdftotext", &["-enc", "UTF-8"].map(String::from), p);
    // to its output, not to a file
    c.arg("-");
    done(c).map(|b| String::from_utf8_lossy(&b).into_owned())
}
/// The size of every page, in points, and whether there are more than these.
pub fn pages(p: &Path) -> Option<(Vec<(f64, f64)>, bool)> {
    let o = run("pdfinfo", &["-f", "1", "-l", &(MAX_PAGES + 1).to_string()].map(String::from), p)?;
    let mut v = sizes(&String::from_utf8_lossy(&o));
    let more = v.len() > MAX_PAGES;
    v.truncate(MAX_PAGES);
    (!v.is_empty()).then_some((v, more))
}
fn sizes(s: &str) -> Vec<(f64, f64)> {
    let mut v: Vec<(f64, f64)> = vec![];
    for l in s.lines().filter(|l| l.starts_with("Page ")) {
        let Some((head, val)) = l.split_once(':') else { continue };
        let mut n = val.split_whitespace();
        if head.ends_with(" size") && head != "Page size" {
            let (w, h) = (n.next().and_then(|x| x.parse().ok()), n.nth(1).and_then(|x| x.parse().ok()));
            let ok = |x: Option<f64>| x.filter(|x| *x > 1. && *x < 50_000.);
            v.push(match (ok(w), ok(h)) {
                (Some(w), Some(h)) => (w, h),
                _ => (595., 842.),
            });
        } else if head.ends_with(" rot") && matches!(n.next(), Some("90" | "270")) {
            if let Some(l) = v.last_mut() {
                *l = (l.1, l.0);
            }
        }
    }
    v
}
/// One page, `px` wide. Pages count from 1.
pub fn draw(p: &Path, page: usize, size: (f64, f64), px: i32) -> Option<(i32, i32, glib::Bytes)> {
    // long narrow pages stay within reason
    let px = (px as f64).min((60e6 * size.0 / size.1).sqrt()).max(16.) as i32;
    let n = page.to_string();
    let h = ((px as f64 * size.1 / size.0).round() as i32).max(1);
    let a = ["-f", &n, "-l", &n, "-cropbox", "-scale-to-x", &px.to_string(), "-scale-to-y", &h.to_string()].map(String::from);
    ppm(run("pdftoppm", &a, p)?)
}
fn ppm(b: Vec<u8>) -> Option<(i32, i32, glib::Bytes)> {
    let mut at = 0;
    let mut word = || {
        let from = at + b[at..].iter().position(|c| !c.is_ascii_whitespace())?;
        let to = from + b[from..].iter().position(|c| c.is_ascii_whitespace())?;
        at = to;
        std::str::from_utf8(&b[from..to]).ok()
    };
    if word()? != "P6" {
        return None;
    }
    let (w, h): (i32, i32) = (word()?.parse().ok()?, word()?.parse().ok()?);
    (word()? == "255").then_some(())?;
    let from = at + 1;
    let len = (w as usize).checked_mul(h as usize)?.checked_mul(3)?;
    (w > 0 && h > 0 && b.len() >= from + len).then(|| (w, h, glib::Bytes::from_owned(b).slice_of(from, len)))
}
trait Slice {
    fn slice_of(self, from: usize, len: usize) -> glib::Bytes;
}
impl Slice for glib::Bytes {
    fn slice_of(self, from: usize, len: usize) -> glib::Bytes {
        glib::Bytes::from_bytes(&self, from..from + len)
    }
}
pub fn texture((w, h, b): (i32, i32, glib::Bytes)) -> gdk::Texture {
    glib::object::Cast::upcast(gdk::MemoryTexture::new(w, h, gdk::MemoryFormat::R8g8b8, &b, w as usize * 3))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn page_sizes_and_pictures() {
        let s = "Title: Page 9 size: 1 x 1\nPages:           2\nPage    1 size:  595.28 x 841.89 pts (A4)\nPage    1 rot:   90\nPage    2 size:  300 x 0 pts\nPage    2 rot:   0\n";
        assert_eq!(sizes(s), [(841.89, 595.28), (595., 842.)]);
        let (w, h, b) = ppm(b"P6\n2 1\n255\nabcdef".to_vec()).unwrap();
        assert_eq!((w, h, &b[..]), (2, 1, &b"abcdef"[..]));
        assert!(ppm(b"P6\n2 2\n255\nabcdef".to_vec()).is_none());
        assert!(ppm(b"".to_vec()).is_none());
    }
}
