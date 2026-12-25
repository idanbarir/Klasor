//! Turning file facts into text: names, sizes, dates and kinds.

use crate::i18n::{tr, trn};
use gtk::glib;

const FSI: char = '\u{2068}';
const LRI: char = '\u{2066}';
const PDI: char = '\u{2069}';

pub fn group(n: usize) -> String {
    let s = n.to_string();
    let mut o = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            o.push(',');
        }
        o.push(c);
    }
    o
}

pub fn size(b: u64) -> String {
    let f = b as f64;
    let s = if b < 1024 {
        format!("{b} B")
    } else if f < 1024f64.powi(2) {
        format!("{:.0} KB", f / 1024.)
    } else if f < 1024f64.powi(3) {
        format!("{:.1} MB", f / 1024f64.powi(2))
    } else if f < 1024f64.powi(4) {
        format!("{:.1} GB", f / 1024f64.powi(3))
    } else {
        format!("{:.1} TB", f / 1024f64.powi(4))
    };
    format!("{LRI}{s}{PDI}")
}

/// Splits "a.tar.gz" into ("a", "tar.gz"); no extension for ".bashrc" or "notes".
pub fn split_ext(name: &str) -> (&str, &str) {
    let Some(i) = name.rfind('.').filter(|&i| i > 0 && i + 1 < name.len()) else { return (name, "") };
    let e = &name[i + 1..];
    if e.contains(' ') || e.chars().count() > 12 {
        return (name, "");
    }
    if let Some(stem) = name[..i].strip_suffix(".tar").filter(|s| !s.is_empty()) {
        return (stem, &name[stem.len() + 1..]);
    }
    (&name[..i], e)
}
pub fn ext(name: &str) -> String {
    let e = split_ext(name).1;
    e.rsplit('.').next().unwrap_or("").to_lowercase()
}

/// A name for display. The extension is isolated so that "2026.xlsx" is not
/// reordered when it follows Hebrew or Arabic, and control characters that
/// could disguise a name are made visible.
pub fn name(raw: &str, is_dir: bool, show_ext: bool) -> String {
    let clean: String = raw
        .chars()
        .map(|c| match c {
            '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => '\u{fffd}',
            c if c.is_control() => '\u{fffd}',
            c => c,
        })
        .collect();
    let (stem, e) = if is_dir { (clean.as_str(), "") } else { split_ext(&clean) };
    match (e.is_empty(), show_ext) {
        (true, _) | (false, false) => stem.to_string(),
        _ => format!("{FSI}{stem}{PDI}.{LRI}{e}{PDI}"),
    }
}
/// Keeps a name or path together inside a sentence of the other direction.
pub fn isolate(s: &str) -> String {
    format!("{FSI}{s}{PDI}")
}
pub fn ltr(s: &str) -> String {
    format!("{LRI}{s}{PDI}")
}

pub const DATES: &[&str] = &["dmy", "slash", "mdy", "iso", "long", "rel"];

pub fn date(secs: i64, style: &str, time: bool) -> String {
    let (Ok(d), Ok(now)) = (glib::DateTime::from_unix_local(secs), glib::DateTime::now_local()) else {
        return String::new();
    };
    let f = |p: &str| d.format(p).map(|s| s.to_string()).unwrap_or_default();
    let (y, m, dd) = (d.year(), d.month(), d.day_of_month());
    let s = match style {
        "slash" => format!("{dd:02}/{m:02}/{y}"),
        "mdy" => format!("{m}/{dd}/{y}"),
        "iso" => format!("{y}-{m:02}-{dd:02}"),
        "long" => long(dd, m, y),
        "rel" => {
            let day = |t: &glib::DateTime| glib::Date::from_dmy(t.day_of_month() as u8, month(t.month()), t.year() as u16).map(|d| d.julian()).unwrap_or(0) as i64;
            match day(&now) - day(&d) {
                0 => tr("today").into(),
                1 => tr("yesterday").into(),
                2 => tr("days2").into(),
                n @ 3..=6 => trn("days", n),
                _ => long(dd, m, y),
            }
        }
        _ => format!("{dd}.{m}.{y}"),
    };
    if time { format!("{s}, {}", ltr(&f("%H:%M"))) } else { s }
}
/// Who may read, write and run a file, as `ls` shows it.
pub fn mode(m: u32) -> String {
    (0..9).rev().map(|i| if m >> i & 1 == 1 { ['x', 'w', 'r'][i % 3] } else { '-' }).collect()
}
fn month(m: i32) -> glib::DateMonth {
    use glib::DateMonth::*;
    [January, February, March, April, May, June, July, August, September, October, November, December][(m - 1) as usize]
}
const DAYS: [[&str; 7]; 2] = [["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"], ["יום שני", "יום שלישי", "יום רביעי", "יום חמישי", "יום שישי", "שבת", "יום ראשון"]];
const MONTHS: [[&str; 12]; 2] = [["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"], ["ינואר", "פברואר", "מרץ", "אפריל", "מאי", "יוני", "יולי", "אוגוסט", "ספטמבר", "אוקטובר", "נובמבר", "דצמבר"]];
/// The heading a date falls under: today, yesterday, a day of the past week,
/// or a month. The number puts the headings in order.
pub fn day_group(secs: i64, now: i64) -> (i64, String) {
    let at = |s| glib::DateTime::from_unix_local(s).ok();
    let (Some(d), Some(n)) = (at(secs), at(now)) else { return (0, "?".into()) };
    let day = |t: &glib::DateTime| glib::Date::from_dmy(t.day_of_month() as u8, month(t.month()), t.year() as u16).map_or(0, |d| d.julian() as i64);
    let l = crate::i18n::rtl() as usize;
    // a month sorts below every single day of the past week
    match day(&n) - day(&d) {
        0 => (day(&d) * 100, tr("today").into()),
        1 => (day(&d) * 100, tr("yesterday").into()),
        2..=6 => (day(&d) * 100, DAYS[l][(d.day_of_week() - 1) as usize].into()),
        _ => (d.year() as i64 * 100 + d.month() as i64, format!("{} {}", MONTHS[l][(d.month() - 1) as usize], d.year())),
    }
}
fn long(d: i32, m: i32, y: i32) -> String {
    const EN: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    const HE: [&str; 12] = ["ינואר", "פברואר", "מרץ", "אפריל", "מאי", "יוני", "יולי", "אוגוסט", "ספטמבר", "אוקטובר", "נובמבר", "דצמבר"];
    if crate::i18n::rtl() { format!("{d} ב{} {y}", HE[(m - 1) as usize]) } else { format!("{d} {} {y}", EN[(m - 1) as usize]) }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Kind {
    pub key: &'static str,
    pub color: u32,
}
/// What a file is, from its extension. The colour marks it in the icon.
pub fn kind(ext: &str) -> Kind {
    let (key, color) = match ext {
        "txt" | "md" | "log" | "conf" | "ini" | "cfg" | "srt" | "vtt" | "csv" | "tsv" => ("k_text", 0x5d6f73),
        "doc" | "docx" | "odt" | "rtf" | "dotx" | "ott" | "pages" => ("k_doc", 0x2f6db5),
        "pdf" | "ps" | "djvu" => ("k_pdf", 0xb93a2b),
        "xls" | "xlsx" | "ods" | "xlsm" | "numbers" => ("k_sheet", 0x2c7a4b),
        "ppt" | "pptx" | "odp" | "key" => ("k_slides", 0xb8590a),
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "tif" | "tiff" | "svg" | "heic" | "avif" | "ico" | "xcf" | "psd" => ("k_image", 0x8a5a1f),
        "mp3" | "flac" | "ogg" | "opus" | "wav" | "m4a" | "aac" | "wma" | "mid" | "aiff" => ("k_audio", 0xa34a7c),
        "mp4" | "mkv" | "webm" | "mov" | "avi" | "m4v" | "wmv" | "mpg" | "mpeg" => ("k_video", 0x4d4a9c),
        "zip" | "7z" | "rar" | "gz" | "xz" | "zst" | "bz2" | "tar" | "tgz" | "txz" | "cab" | "iso" => ("k_archive", 0x7a6231),
        "deb" | "rpm" | "flatpak" | "flatpakref" | "snap" => ("k_package", 0xa0522d),
        "appimage" | "desktop" | "exe" | "msi" => ("k_app", 0x5b4b8a),
        "rs" | "py" | "js" | "ts" | "c" | "h" | "cpp" | "java" | "go" | "sh" | "json" | "xml" | "yml" | "yaml" | "toml" | "css" | "sql" => ("k_code", 0x3d4a8a),
        "html" | "htm" | "url" | "webloc" => ("k_web", 0x1f7a8c),
        "epub" | "mobi" | "azw3" | "fb2" => ("k_book", 0x6d4c8f),
        "ttf" | "otf" | "woff" | "woff2" => ("k_font", 0x4a5560),
        _ => ("k_file", 0x6b757b),
    };
    Kind { key, color }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn extensions() {
        assert_eq!(split_ext("a.tar.gz"), ("a", "tar.gz"));
        assert_eq!(split_ext(".bashrc"), (".bashrc", ""));
        assert_eq!(split_ext("סיכום 17.12.docx"), ("סיכום 17.12", "docx"));
        assert_eq!(split_ext("פרק 3. סוף הדרך"), ("פרק 3. סוף הדרך", ""));
        assert_eq!(split_ext("dot."), ("dot.", ""));
        assert_eq!(ext("A.TAR.GZ"), "gz");
    }
    #[test]
    fn names_isolate_the_extension_and_expose_tricks() {
        assert_eq!(name("תקציב 2026.xlsx", false, true), "\u{2068}תקציב 2026\u{2069}.\u{2066}xlsx\u{2069}");
        assert_eq!(name("a.txt", false, false), "a");
        assert_eq!(name("v1.2", true, false), "v1.2");
        assert!(name("evil\u{202e}gpj.exe", false, true).contains('\u{fffd}'));
    }
    #[test]
    fn headings_by_day() {
        let t = |d: i32, m: i32| glib::DateTime::from_local(2026, m, d, 12, 0, 0.).unwrap().to_unix();
        let now = t(24, 12);
        let g = |d, m| day_group(t(d, m), now);
        assert_eq!((g(24, 12).1, g(23, 12).1, g(21, 12).1, g(3, 12).1, g(30, 11).1), ("Today".into(), "Yesterday".into(), "Monday".into(), "December 2026".into(), "November 2026".into()));
        let order: Vec<i64> = [g(24, 12), g(23, 12), g(18, 12), g(17, 12), g(1, 12), g(30, 11), g(1, 1)].map(|x| x.0).into();
        assert!(order.windows(2).all(|w| w[0] >= w[1]) && order[2] > order[3]);
        assert_eq!(g(17, 12).0, g(1, 12).0);
    }
    #[test]
    fn sizes_and_groups() {
        assert_eq!(size(0), ltr("0 B"));
        assert_eq!(size(94 * 1024), ltr("94 KB"));
        assert_eq!(size(1887437), ltr("1.8 MB"));
        assert_eq!(group(1234567), "1,234,567");
    }
}
