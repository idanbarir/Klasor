//! What a camera or a phone wrote into a picture or a film: when, with what
//! and where; and what a sound file says about itself.

use crate::files::Entry;
use crate::format::{self, ltr};
use exif::{Exif, In, Tag, Value};
use lofty::prelude::*;
use std::path::Path;

/// A line of details: the name of its label, and what it says.
#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    /// Seconds since 1970.
    Taken(i64),
    Text(&'static str, String),
}

fn has_exif(ext: &str) -> bool {
    matches!(ext, "jpg" | "jpeg" | "tif" | "tiff" | "heic" | "avif" | "webp" | "png")
}
fn is_film(ext: &str) -> bool {
    matches!(ext, "mp4" | "m4v" | "mov")
}
/// Can the file know when it was taken?
pub fn may_know(ext: &str) -> bool {
    has_exif(ext) || is_film(ext)
}
/// All there is to say, in the order to show it.
pub fn read(e: &Entry) -> Vec<Line> {
    if e.is_dir || e.size == 0 {
        return vec![];
    }
    let ext = e.ext();
    // a damaged file must not bring the app down
    std::panic::catch_unwind(|| match () {
        _ if has_exif(&ext) => open(&e.path).map(|x| photo(&x)).unwrap_or_default(),
        _ if is_film(&ext) => film(&e.path).map(Line::Taken).into_iter().collect(),
        _ if format::kind(&ext).key == "k_audio" => sound(&e.path).unwrap_or_default(),
        _ => vec![],
    })
    .unwrap_or_default()
}
/// When it was taken, in seconds since 1970.
pub fn taken(p: &Path, ext: &str) -> Option<i64> {
    std::panic::catch_unwind(|| if is_film(ext) { film(p) } else if has_exif(ext) { time(&open(p)?) } else { None }).ok().flatten()
}
fn open(p: &Path) -> Option<Exif> {
    let mut f = std::io::BufReader::new(std::fs::File::open(p).ok()?);
    let mut r = exif::Reader::new();
    r.continue_on_error(true);
    r.read_from_container(&mut f).or_else(|e| e.distill_partial_result(|_| {})).ok()
}
fn film(p: &Path) -> Option<i64> {
    crate::facts::mp4(p)?.1
}

fn text(x: &Exif, t: Tag) -> Option<String> {
    let Value::Ascii(v) = &x.get_field(t, In::PRIMARY)?.value else { return None };
    let s = String::from_utf8_lossy(v.first()?).trim_matches(|c: char| c.is_whitespace() || c.is_control()).to_string();
    (!s.is_empty()).then_some(s)
}
fn number(x: &Exif, t: Tag) -> Option<f64> {
    match &x.get_field(t, In::PRIMARY)?.value {
        Value::Rational(v) => Some(v.first()?.to_f64()),
        v => v.get_uint(0).map(Into::into),
    }
    .filter(|v| v.is_finite() && *v > 0.)
}
fn time(x: &Exif) -> Option<i64> {
    [Tag::DateTimeOriginal, Tag::DateTimeDigitized].into_iter().find_map(|t| clock(&text(x, t)?))
}
/// "2025:12:25 18:03:11", by the clock of the place where it was taken.
fn clock(s: &str) -> Option<i64> {
    let v: Vec<i32> = s.split(|c: char| !c.is_ascii_digit()).filter(|s| !s.is_empty()).map_while(|s| s.parse().ok()).collect();
    let [y, m, d, h, min, sec, ..] = v[..] else { return None };
    // cameras whose clock was never set write zeros
    if y < 1826 {
        return None;
    }
    gtk::glib::DateTime::from_local(y, m, d, h, min, sec.min(59) as f64).ok().map(|d| d.to_unix())
}
fn photo(x: &Exif) -> Vec<Line> {
    let mut out: Vec<Line> = time(x).map(Line::Taken).into_iter().collect();
    let (make, model) = (text(x, Tag::Make), text(x, Tag::Model));
    let camera = match (make, model) {
        (Some(a), Some(b)) => {
            // "Canon" and "Canon EOS 80D"
            let first = a.split(' ').next().unwrap_or("").to_lowercase();
            Some(if b.to_lowercase().starts_with(&first) { b } else { format!("{a} {b}") })
        }
        (a, b) => b.or(a),
    };
    out.extend(camera.map(|c| Line::Text("ph_camera", ltr(&c))));
    out.extend(text(x, Tag::LensModel).map(|c| Line::Text("ph_lens", ltr(&c))));
    let round = |v: f64| format!("{}", (v * 10.).round() / 10.);
    let how: Vec<String> = [
        number(x, Tag::ExposureTime).map(|t| if t < 0.3 { format!("1/{} s", (1. / t).round()) } else { format!("{} s", round(t)) }),
        number(x, Tag::FNumber).map(|f| format!("f/{}", round(f))),
        number(x, Tag::PhotographicSensitivity).map(|i| format!("ISO {i}")),
        number(x, Tag::FocalLengthIn35mmFilm).or(number(x, Tag::FocalLength)).map(|f| format!("{} mm", round(f))),
    ]
    .into_iter()
    .flatten()
    .collect();
    if !how.is_empty() {
        out.push(Line::Text("ph_how", ltr(&how.join(" · "))));
    }
    if let (Some(a), Some(b)) = (angle(x, Tag::GPSLatitude, Tag::GPSLatitudeRef), angle(x, Tag::GPSLongitude, Tag::GPSLongitudeRef)) {
        // "nowhere" is written as zeros
        if a.abs() + b.abs() > 1e-4 {
            out.push(Line::Text("ph_where", ltr(&format!("{a:.5}, {b:.5}"))));
        }
    }
    out
}
fn angle(x: &Exif, t: Tag, side: Tag) -> Option<f64> {
    let Value::Rational(v) = &x.get_field(t, In::PRIMARY)?.value else { return None };
    let a: f64 = v.iter().take(3).zip([1., 60., 3600.]).map(|(r, d)| if r.denom == 0 { 0. } else { r.to_f64() / d }).sum();
    let back = text(x, side).is_some_and(|s| s.starts_with(['S', 'W']));
    (a <= 180.).then_some(if back { -a } else { a })
}

fn sound(p: &Path) -> Option<Vec<Line>> {
    let f = lofty::read_from_path(p).ok()?;
    let t = f.primary_tag().or(f.first_tag())?;
    let all = [("au_title", t.title()), ("au_artist", t.artist()), ("au_album", t.album()), ("au_year", t.year().map(|y| y.to_string().into()))];
    Some(all.into_iter().filter_map(|(k, v)| v.map(|v| v.trim().to_string()).filter(|v| !v.is_empty()).map(|v| Line::Text(k, format::isolate(&v)))).collect())
}
/// The picture of the album, as it is in the file.
pub fn cover(p: &Path) -> Option<Vec<u8>> {
    std::panic::catch_unwind(|| {
        let f = lofty::read_from_path(p).ok()?;
        let v = f.tags().iter().flat_map(|t| t.pictures()).collect::<Vec<_>>();
        let front = v.iter().find(|p| p.pic_type() == lofty::picture::PictureType::CoverFront);
        front.or(v.first()).map(|p| p.data().to_vec()).filter(|d| d.len() < 20 << 20)
    })
    .ok()
    .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use exif::experimental::Writer;
    use exif::{Field, Rational};
    fn tiff(v: Vec<(Tag, Value)>) -> Vec<u8> {
        let v: Vec<Field> = v.into_iter().map(|(tag, value)| Field { tag, ifd_num: In::PRIMARY, value }).collect();
        let mut w = Writer::new();
        v.iter().for_each(|f| w.push_field(f));
        let mut b = std::io::Cursor::new(vec![]);
        w.write(&mut b, false).unwrap();
        b.into_inner()
    }
    #[test]
    fn photo_details() {
        let s = |s: &str| Value::Ascii(vec![s.as_bytes().to_vec()]);
        let r = |a: &[(u32, u32)]| Value::Rational(a.iter().map(|(n, d)| Rational { num: *n, denom: *d }).collect());
        let b = tiff(vec![
            (Tag::Make, s("Canon")),
            (Tag::Model, s("Canon EOS 80D ")),
            (Tag::DateTimeOriginal, s("2025:12:25 18:03:11")),
            (Tag::ExposureTime, r(&[(10, 1250)])),
            (Tag::FNumber, r(&[(18, 10)])),
            (Tag::PhotographicSensitivity, Value::Short(vec![100])),
            (Tag::FocalLength, r(&[(50, 1)])),
            (Tag::GPSLatitude, r(&[(31, 1), (46, 1), (30, 1)])),
            (Tag::GPSLatitudeRef, s("N")),
            (Tag::GPSLongitude, r(&[(35, 1), (12, 1), (0, 1)])),
            (Tag::GPSLongitudeRef, s("W")),
        ]);
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("a.tif");
        std::fs::write(&p, b).unwrap();
        let at = gtk::glib::DateTime::from_local(2025, 12, 25, 18, 3, 11.).unwrap().to_unix();
        let x = |k, v: &str| Line::Text(k, ltr(v));
        assert_eq!(read(&Entry::new(p.clone())), [Line::Taken(at), x("ph_camera", "Canon EOS 80D"), x("ph_how", "1/125 s · f/1.8 · ISO 100 · 50 mm"), x("ph_where", "31.77500, -35.20000")]);
        assert_eq!(taken(&p, "tif"), Some(at));
        assert_eq!(clock("0000:00:00 00:00:00"), None);
        assert_eq!(clock("    :  :     :  :  "), None);
        for x in ["jpg", "heic", "png", "webp", "mov", "mp3", "flac"] {
            let p = t.path().join(format!("bad.{x}"));
            std::fs::write(&p, (0..999u32).map(|i| (i * 7919 >> 3) as u8).collect::<Vec<_>>()).unwrap();
            assert_eq!(read(&Entry::new(p.clone())), []);
            assert_eq!(cover(&p), None);
        }
    }
}
