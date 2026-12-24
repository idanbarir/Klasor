//! Facts read from inside a file: pages, words, dimensions, length.

use crate::files::Entry;
use crate::format::{group, kind, ltr};
use crate::i18n::{count, tr, trn};
use lofty::prelude::*;
use std::io::{Read, Seek};
use std::path::Path;

#[derive(Clone, Debug, PartialEq)]
pub enum Fact {
    Pages(usize, usize),
    Sheets(usize),
    Lines(usize),
    Items(usize),
    Pixels(i32, i32),
    Seconds(u64),
}
impl Fact {
    pub fn label(&self) -> &'static str {
        tr(match self {
            Fact::Pixels(..) => "dimensions",
            Fact::Seconds(_) => "length",
            _ => "content",
        })
    }
    pub fn text(&self) -> String {
        match *self {
            Fact::Pages(p, 0) => count("page1", "pages", p),
            Fact::Pages(p, w) => format!("{}, {}", count("page1", "pages", p), trn("words", group(w))),
            Fact::Sheets(n) => count("sheet1", "sheets", n),
            Fact::Lines(n) => count("line1", "lines", n),
            Fact::Items(n) => count("item1", "items", n),
            Fact::Pixels(w, h) => ltr(&format!("{w} × {h}")),
            Fact::Seconds(s) if s >= 3600 => ltr(&format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)),
            Fact::Seconds(s) => ltr(&format!("{}:{:02}", s / 60, s % 60)),
        }
    }
}

const MAX_XML: u64 = 4 << 20;
fn part(p: &Path, name: &str) -> Option<String> {
    let mut z = zip::ZipArchive::new(std::fs::File::open(p).ok()?).ok()?;
    let f = z.by_name(name).ok()?;
    let mut s = String::new();
    f.take(MAX_XML).read_to_string(&mut s).ok()?;
    Some(s)
}
fn tag(x: &str, name: &str) -> Option<usize> {
    let i = x.find(&format!("<{name}>"))? + name.len() + 2;
    x[i..].split('<').next()?.trim().parse().ok()
}
fn attr(x: &str, name: &str) -> Option<usize> {
    let i = x.find(&format!("{name}=\""))? + name.len() + 2;
    x[i..].split('"').next()?.parse().ok()
}

/// `None` when there is nothing useful to say. A damaged file must never
/// bring the app down, so panics inside the parsers are contained.
pub fn read(e: &Entry) -> Option<Fact> {
    if e.is_dir || e.size == 0 {
        return None;
    }
    std::panic::catch_unwind(|| inner(&e.path, &e.ext(), e.size)).ok().flatten()
}
fn inner(p: &Path, ext: &str, size: u64) -> Option<Fact> {
    match ext {
        "docx" => {
            let x = part(p, "docProps/app.xml")?;
            Some(Fact::Pages(tag(&x, "Pages")?, tag(&x, "Words").unwrap_or(0)))
        }
        "odt" => {
            let x = part(p, "meta.xml")?;
            Some(Fact::Pages(attr(&x, "meta:page-count")?, attr(&x, "meta:word-count").unwrap_or(0)))
        }
        "xlsx" => Some(Fact::Sheets(part(p, "xl/workbook.xml")?.matches("<sheet ").count())),
        "ods" => Some(Fact::Sheets(attr(&part(p, "meta.xml")?, "meta:table-count")?)),
        "pdf" if size < 60 << 20 => Some(Fact::Pages(lopdf::Document::load(p).ok()?.get_pages().len(), 0)).filter(|f| *f != Fact::Pages(0, 0)),
        "zip" => Some(Fact::Items(zip::ZipArchive::new(std::fs::File::open(p).ok()?).ok()?.file_names().filter(|n| !n.ends_with('/')).count())),
        "txt" | "md" | "csv" | "srt" | "log" if size < 20 << 20 => {
            let b = std::fs::read(p).ok()?;
            Some(Fact::Lines(b.iter().filter(|c| **c == b'\n').count() + usize::from(b.last() != Some(&b'\n'))))
        }
        _ => match kind(ext).key {
            "k_image" => gtk::gdk_pixbuf::Pixbuf::file_info(p).map(|(_, w, h)| Fact::Pixels(w, h)),
            "k_audio" => seconds(p),
            "k_video" if matches!(ext, "mp4" | "m4v" | "mov") => mp4(p).map(Fact::Seconds),
            _ => None,
        },
    }
}
fn seconds(p: &Path) -> Option<Fact> {
    let s = lofty::read_from_path(p).ok()?.properties().duration().as_secs();
    (s > 0).then_some(Fact::Seconds(s))
}
/// Walks the boxes of an MP4 to its movie header; only headers are read.
fn mp4(p: &Path) -> Option<u64> {
    let mut f = std::fs::File::open(p).ok()?;
    let mut h = [0u8; 16];
    for _ in 0..200 {
        f.read_exact(&mut h[..8]).ok()?;
        let mut len = u32::from_be_bytes(h[..4].try_into().unwrap()) as u64;
        let name: [u8; 4] = h[4..8].try_into().unwrap();
        let mut head = 8;
        if len == 1 {
            f.read_exact(&mut h[8..16]).ok()?;
            len = u64::from_be_bytes(h[8..16].try_into().unwrap());
            head = 16;
        }
        match &name {
            b"moov" => continue,
            b"mvhd" => {
                let mut b = [0u8; 32];
                f.read_exact(&mut b).ok()?;
                let n = |i: usize| u32::from_be_bytes(b[i..i + 4].try_into().unwrap()) as u64;
                let (scale, dur) = if b[0] == 1 { (n(20), n(24) << 32 | n(28)) } else { (n(12), n(16)) };
                return dur.checked_div(scale);
            }
            _ => f.seek(std::io::SeekFrom::Current(i64::try_from(len.checked_sub(head)?).ok()?)).ok()?,
        };
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    fn zipped(p: &Path, name: &str, body: &str) {
        let mut z = zip::ZipWriter::new(std::fs::File::create(p).unwrap());
        z.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(body.as_bytes()).unwrap();
        z.finish().unwrap();
    }
    #[test]
    fn reads_facts_and_survives_rubbish() {
        let t = tempfile::tempdir().unwrap();
        let f = |n: &str| t.path().join(n);
        zipped(&f("a.docx"), "docProps/app.xml", "<P><Pages>3</Pages><Words>980</Words></P>");
        zipped(&f("a.odt"), "meta.xml", r#"<m meta:page-count="2" meta:word-count="610"/>"#);
        zipped(&f("a.xlsx"), "xl/workbook.xml", r#"<sheets><sheet name="1"/><sheet name="2"/></sheets>"#);
        std::fs::write(f("a.txt"), "a\nb\nc").unwrap();
        let g = |n: &str| read(&Entry::new(f(n)));
        assert_eq!(g("a.docx"), Some(Fact::Pages(3, 980)));
        assert_eq!(g("a.odt"), Some(Fact::Pages(2, 610)));
        assert_eq!(g("a.xlsx"), Some(Fact::Sheets(2)));
        assert_eq!(g("a.txt"), Some(Fact::Lines(3)));
        let mut mv = vec![0, 0, 0, 8];
        mv.extend(b"free\0\0\0\x74moov\0\0\0\x6cmvhd");
        mv.extend([0u8; 12]);
        mv.extend(1000u32.to_be_bytes());
        mv.extend(65_500u32.to_be_bytes());
        mv.extend([0u8; 80]);
        std::fs::write(f("a.mp4"), mv).unwrap();
        assert_eq!(g("a.mp4"), Some(Fact::Seconds(65)));
        for x in ["pdf", "docx", "zip", "png", "mp3", "mp4", "flac", "m4a", "odt"] {
            let p = f(&format!("bad.{x}"));
            std::fs::write(&p, (0..999u32).map(|i| (i * 7919 >> 3) as u8).collect::<Vec<_>>()).unwrap();
            read(&Entry::new(p));
        }
    }
}
