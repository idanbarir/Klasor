//! Colours. Each scheme is a hue and three strengths; the rest is worked out
//! in OKLCH, so that all schemes are equally readable in light and dark.

use crate::config;
use gtk::gio;
use gtk::prelude::*;

pub const PALETTES: &[(&str, f64, f64, f64, f64)] = &[
    // name, hue, chrome tint, accent strength, folder strength
    ("gray", 250., 0.004, 0.09, 0.055),
    ("petrol", 205., 0.018, 0.08, 0.085),
    ("blue", 255., 0.016, 0.15, 0.12),
    ("plum", 335., 0.014, 0.12, 0.09),
    ("olive", 115., 0.018, 0.08, 0.08),
];
pub const HUES: &[(&str, f64)] = &[("red", 25.), ("orange", 60.), ("green", 150.), ("teal", 195.), ("blue", 255.), ("purple", 305.), ("pink", 355.)];

pub fn oklch(l: f64, c: f64, h: f64) -> [f64; 3] {
    let (a, b) = (c * h.to_radians().cos(), c * h.to_radians().sin());
    let l_ = (l + 0.3963377774 * a + 0.2158037573 * b).powi(3);
    let m_ = (l - 0.1055613458 * a - 0.0638541728 * b).powi(3);
    let s_ = (l - 0.0894841775 * a - 1.2914855480 * b).powi(3);
    [
        4.0767416621 * l_ - 3.3077115913 * m_ + 0.2309699292 * s_,
        -1.2684380046 * l_ + 2.6097574011 * m_ - 0.3413193965 * s_,
        -0.0041960863 * l_ - 0.7034186147 * m_ + 1.7076147010 * s_,
    ]
    .map(|x| if x <= 0.0031308 { 12.92 * x } else { 1.055 * x.powf(1. / 2.4) - 0.055 }.clamp(0., 1.))
}
/// Lightness, strength and hue of a colour: `oklch` the other way.
fn parts(c: [f64; 3]) -> (f64, f64, f64) {
    let [r, g, b] = c.map(|x| if x <= 0.04045 { x / 12.92 } else { ((x + 0.055) / 1.055f64).powf(2.4) });
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    let x = 1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s;
    let y = 0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s;
    (0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s, x.hypot(y), y.atan2(x).to_degrees().rem_euclid(360.))
}
fn is_hex(c: &str) -> bool {
    c.len() == 7 && c.starts_with('#') && c[1..].bytes().all(|b| b.is_ascii_hexdigit())
}
fn unhex(s: &str) -> [f64; 3] {
    [1, 3, 5].map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap_or(0) as f64 / 255.)
}
pub fn hex(c: [f64; 3]) -> String {
    let [r, g, b] = c.map(|x| (x * 255.).round() as u8);
    format!("#{r:02x}{g:02x}{b:02x}")
}
/// Five steps of a colour that the user chose, for Klasor's icon: a dark
/// pair and three lighter ones. Very dark and very light ones are evened out.
pub fn steps(c: &str) -> Option<[u32; 5]> {
    let (l, c, h) = parts(unhex(Some(c).filter(|c| is_hex(c))?));
    let l = l.clamp(0.5, 0.75);
    let n = |l, c| oklch(l, c, h).iter().fold(0, |n, x| n << 8 | (x * 255.).round() as u32);
    Some([n(l, c), n(l - 0.14, c * 0.9), n(l + 0.19, c * 0.85), n(l + 0.08, c), n(l - 0.06, c)])
}
pub fn mark(name: &str, dark: bool) -> Option<[f64; 3]> {
    let h = HUES.iter().find(|x| x.0 == name)?.1;
    Some(if dark { oklch(0.79, 0.12, h) } else { oklch(0.5, 0.15, h) })
}

fn interface() -> Option<gio::Settings> {
    let id = "org.gnome.desktop.interface";
    gio::SettingsSchemaSource::default()?.lookup(id, true)?;
    Some(gio::Settings::new(id))
}
fn system_dark(s: &gio::Settings) -> bool {
    s.string("color-scheme") == "prefer-dark" || s.string("gtk-theme").to_lowercase().contains("dark")
}
pub fn dark() -> bool {
    match config::get(|c| c.mode.clone()).as_str() {
        "dark" => true,
        "light" => false,
        _ => interface().is_some_and(|s| system_dark(&s)),
    }
}
/// Calls back when the system switches between light and dark.
pub fn watch(f: impl Fn() + 'static) {
    if let Some(s) = interface() {
        s.connect_changed(None, move |_, k| {
            if k == "color-scheme" || k == "gtk-theme" {
                f()
            }
        });
        std::mem::forget(s); // lives as long as the app
    }
}

pub struct Colors {
    pub folder: [f64; 3],
    pub folder_back: [f64; 3],
}
/// A scheme by its name, or made from one colour. Of that one the hue and the
/// strength are kept, up to what stays readable; the lightness is only right
/// for the folders.
fn strengths(p: &str) -> (f64, f64, f64, f64) {
    if is_hex(p) {
        let (_, c, h) = parts(unhex(p));
        return (h, (c * 0.13).min(0.018), c.min(0.15), c.min(0.16));
    }
    let x = PALETTES.iter().find(|x| x.0 == p).unwrap_or(&PALETTES[0]);
    (x.1, x.2, x.3, x.4)
}
/// How light folders are: as the colour that the user chose, within reason.
fn folder_light(p: &str, dark: bool) -> f64 {
    let usual = if dark { 0.73 } else { 0.68 };
    if is_hex(p) { parts(unhex(p)).0.clamp(usual - 0.16, usual + 0.12) } else { usual }
}
pub fn colors() -> Colors {
    let p = config::get(|c| c.palette.clone());
    let (h, _, _, f) = strengths(&p);
    if is_hex(&p) {
        let l = folder_light(&p, dark());
        return Colors { folder: oklch(l, f, h), folder_back: oklch(l - 0.14, f, h) };
    }
    if dark() {
        Colors { folder: oklch(0.73, f, h), folder_back: oklch(0.58, f, h) }
    } else {
        Colors { folder: oklch(0.68, f, h), folder_back: oklch(0.55, f, h) }
    }
}

fn vars(p: &str, dark: bool) -> Vec<(&'static str, String)> {
    let (h, c, a, f) = strengths(p);
    let k = |l, c| hex(oklch(l, c, h));
    if dark {
        vec![("chrome", k(0.24, c)), ("bar", k(0.29, c)), ("bg", k(0.205, c)), ("ink", k(0.94, c)), ("dim", k(0.75, c)), ("line", k(0.38, c)), ("hov", k(0.31, c)), ("sel", k(0.42, a * 0.6)), ("acc", k(0.8, a)), ("onacc", "#111111".into()), ("bad", "#ff9c8c".into()), ("fold", k(folder_light(p, true), f))]
    } else {
        vec![("chrome", k(0.89, c)), ("bar", k(0.955, c * 0.6)), ("bg", "#ffffff".into()), ("ink", k(0.25, c)), ("dim", k(0.47, c)), ("line", k(0.86, c)), ("hov", k(0.945, c)), ("sel", k(0.875, a * 0.4)), ("acc", k(0.45, a)), ("onacc", "#ffffff".into()), ("bad", "#a92a1c".into()), ("fold", k(folder_light(p, false), f))]
    }
}

/// One of the colours in use now, for what is not drawn with CSS.
pub fn color(name: &str) -> [f64; 3] {
    let v = vars(&config::get(|c| c.palette.clone()), dark());
    unhex(&v.iter().find(|x| x.0 == name).unwrap().1)
}

/// The CSS class of a colour: one of HUES, or "#rrggbb".
pub fn hue(c: &str) -> String {
    format!("hue-{}", c.replace('#', "x"))
}
thread_local!(static TRIED: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) });
/// Lets a colour be seen before it is in the settings.
pub fn try_color(c: Option<&str>) {
    if let Some(c) = c.filter(|c| c.starts_with('#')) {
        TRIED.set(Some(c.into()));
        crate::window::restyle();
    }
}
/// The colours that the user mixed.
fn mixed() -> Vec<String> {
    let mut v: Vec<String> = config::get(|c| c.tags.iter().filter_map(|t| t.color.clone()).chain(c.side.iter().filter_map(|s| s.color.clone())).collect());
    v.extend(TRIED.with_borrow(|t| t.clone()));
    // nothing but a colour gets into the style
    v.retain(|c| is_hex(c));
    v.sort();
    v.dedup();
    v
}
pub fn css() -> String {
    let (p, text) = config::get(|c| (c.palette.clone(), c.text));
    let d = dark();
    let mut s = String::new();
    for (k, v) in vars(&p, d) {
        s += &format!("@define-color k_{k} {v};\n");
    }
    s += &format!("window.klasor{{font-size:{text}px;}}\n.small{{font-size:{}px;}}\n", (text as f64 * 0.88).round());
    let own = Some(p.as_str()).filter(|p| is_hex(p));
    for (n, p) in PALETTES.iter().map(|x| (x.0, x.0)).chain(own.map(|p| ("own", p))) {
        let v = vars(p, d);
        let g = |k| &v.iter().find(|x| x.0 == k).unwrap().1;
        s += &format!(".pal-{n}{{background:linear-gradient({0} 0%,{0} 34%,{1} 34%);border:1px solid {2};}}\n.pal-{n} box{{background:{3};border-radius:4px;}}\n", g("chrome"), g("bg"), g("line"), g("fold"));
    }
    for (n, _) in HUES {
        let c = hex(mark(n, d).unwrap());
        s += &format!(".klasor button.sw.sw-{n}{{background:{c};}}\n.klasor .hue-{n},.klasor glyph.hue-{n}{{color:{c};}}\n");
    }
    for c in mixed() {
        let n = hue(&c);
        s += &format!(".klasor .{n},.klasor glyph.{n}{{color:{c};}}\n");
    }
    for p in (80..=180).step_by(5) {
        s += &format!(".klasor .files.t{p}{{font-size:{}px;}}\n.klasor .files.t{p} .small{{font-size:{}px;}}\n", (text * p) as f64 / 100., ((text * p) as f64 * 0.0088).round());
    }
    s + include_str!("style.css")
}

#[cfg(test)]
mod tests {
    use super::*;
    fn lum(c: [f64; 3]) -> f64 {
        let l = c.map(|x| if x <= 0.04045 { x / 12.92 } else { ((x + 0.055) / 1.055f64).powf(2.4) });
        0.2126 * l[0] + 0.7152 * l[1] + 0.0722 * l[2]
    }
    #[test]
    fn there_and_back() {
        for c in ["#7b4bc9", "#ffffff", "#000000", "#e01b24", "#f6d32d", "#123456"] {
            let (l, s, h) = parts(unhex(c));
            assert_eq!(hex(oklch(l, s, h)), c);
        }
        assert!(!is_hex("#12345") && !is_hex("#12345g") && !is_hex("gray") && !is_hex("#ab}{x;"));
    }
    #[test]
    fn every_scheme_is_readable() {
        // the edges of the colour cube, and some between them
        let own = (0..125).map(|i| hex([i / 25, i / 5 % 5, i % 5].map(|x| x as f64 / 4.)));
        for p in PALETTES.iter().map(|x| x.0.to_string()).chain(own) {
            let p = p.as_str();
            for d in [false, true] {
                let v = vars(p, d);
                let g = |k| lum(unhex(&v.iter().find(|x| x.0 == k).unwrap().1));
                for (a, b) in [("ink", "bg"), ("ink", "sel"), ("ink", "bar"), ("dim", "bg"), ("dim", "bar"), ("dim", "chrome"), ("acc", "bar"), ("onacc", "acc"), ("bg", "bad")] {
                    let (x, y) = (g(a), g(b));
                    let r = (x.max(y) + 0.05) / (x.min(y) + 0.05);
                    assert!(r >= 4.5, "{p} dark={d}: {a} on {b} is {r:.2}");
                }
            }
        }
    }
}
