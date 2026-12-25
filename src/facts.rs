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
            "k_video" if matches!(ext, "mp4" | "m4v" | "mov") => mp4(p).map(|x| Fact::Seconds(x.0)),
            _ => None,
        },
    }
}
fn seconds(p: &Path) -> Option<Fact> {
    let s = lofty::read_from_path(p).ok()?.properties().duration().as_secs();
    (s > 0).then_some(Fact::Seconds(s))
}
/// How long an MP4 is and when it was made, from its movie header. Only
/// headers are read.
pub fn mp4(p: &Path) -> Option<(u64, Option<i64>)> {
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
                let (scale, dur, made) = if b[0] == 1 { (n(20), n(24) << 32 | n(28), n(4) << 32 | n(8)) } else { (n(12), n(16), n(4)) };
                // counted from 1904; some programs write nothing, or count from 1970
                return Some((dur.checked_div(scale)?, (made as i64).checked_sub(2_082_844_800).filter(|t| *t > 0)));
            }
            _ => f.seek(std::io::SeekFrom::Current(i64::try_from(len.checked_sub(head)?).ok()?)).ok()?,
        };
    }
    None
}

/// How many quarter turns to the right a film asks for: phones write what the
/// camera saw, and how it was held.
pub fn turn(p: &Path) -> u8 {
    fn walk(f: &mut std::fs::File, end: u64, depth: u8) -> Option<u8> {
        for _ in 0..200 {
            let at = f.stream_position().ok()?;
            if at + 8 > end {
                return None;
            }
            let mut h = [0u8; 16];
            f.read_exact(&mut h[..8]).ok()?;
            let mut len = u32::from_be_bytes(h[..4].try_into().unwrap()) as u64;
            if len == 1 {
                f.read_exact(&mut h[8..16]).ok()?;
                len = u64::from_be_bytes(h[8..16].try_into().unwrap());
            }
            // the last box may go on to the end of the file
            let to = if len == 0 { end } else { at.checked_add(len.max(8))?.min(end) };
            match &h[4..8] {
                b"moov" | b"trak" if depth < 3 => if let Some(t) = walk(f, to, depth + 1) { return Some(t) },
                b"tkhd" => {
                    let mut b = [0u8; 96];
                    f.read_exact(&mut b[..1]).ok()?;
                    let skip = if b[0] == 1 { 52 } else { 40 };
                    f.read_exact(&mut b[1..skip + 44]).ok()?;
                    let n = |i: usize| i32::from_be_bytes(b[skip + i * 4..skip + i * 4 + 4].try_into().unwrap()) >> 16;
                    // sound has no size
                    if n(9) > 0 && n(10) > 0 {
                        return Some(match (n(0), n(1), n(3), n(4)) {
                            (0, 1, -1, 0) => 1,
                            (-1, 0, 0, -1) => 2,
                            (0, -1, 1, 0) => 3,
                            _ => 0,
                        });
                    }
                }
                _ => {}
            }
            f.seek(std::io::SeekFrom::Start(to)).ok()?;
        }
        None
    }
    let Ok(mut f) = std::fs::File::open(p) else { return 0 };
    let end = f.metadata().map_or(0, |m| m.len());
    walk(&mut f, end, 0).unwrap_or(0)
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
        // a sound track, then a film that was held upright
        let track = |w: u32, m: [i32; 9]| {
            let mut b = vec![0u8, 0, 0, 100];
            b.extend(b"trak\0\0\0\x5ctkhd");
            b.extend([0u8; 40]);
            m.iter().for_each(|x| b.extend((x << 16).to_be_bytes()));
            b.extend((w << 16).to_be_bytes());
            b.extend((w << 16).to_be_bytes());
            b
        };
        let mut mv = vec![0, 0, 0, 208];
        mv.extend(b"moov");
        mv.extend(track(0, [1, 0, 0, 0, 1, 0, 0, 0, 0]));
        mv.extend(track(640, [0, 1, 0, -1, 0, 0, 640, 0, 0]));
        std::fs::write(f("t.mp4"), mv).unwrap();
        assert_eq!((turn(&f("t.mp4")), turn(&f("a.mp4")), turn(&f("a.docx"))), (1, 0, 0));
        for x in ["pdf", "docx", "zip", "png", "mp3", "mp4", "flac", "m4a", "odt"] {
            let p = f(&format!("bad.{x}"));
            std::fs::write(&p, (0..999u32).map(|i| (i * 7919 >> 3) as u8).collect::<Vec<_>>()).unwrap();
            read(&Entry::new(p));
        }
    }
}
