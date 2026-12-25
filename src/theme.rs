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
pub fn hex(c: [f64; 3]) -> String {
    let [r, g, b] = c.map(|x| (x * 255.).round() as u8);
    format!("#{r:02x}{g:02x}{b:02x}")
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
fn strengths(p: &str) -> (f64, f64, f64, f64) {
    let x = PALETTES.iter().find(|x| x.0 == p).unwrap_or(&PALETTES[0]);
    (x.1, x.2, x.3, x.4)
}
pub fn colors() -> Colors {
    let (h, _, _, f) = strengths(&config::get(|c| c.palette.clone()));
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
        vec![("chrome", k(0.24, c)), ("bar", k(0.29, c)), ("bg", k(0.205, c)), ("ink", k(0.94, c)), ("dim", k(0.75, c)), ("line", k(0.38, c)), ("hov", k(0.31, c)), ("sel", k(0.42, a * 0.6)), ("acc", k(0.8, a)), ("onacc", "#111111".into()), ("bad", "#ff9c8c".into()), ("fold", k(0.73, f))]
    } else {
        vec![("chrome", k(0.89, c)), ("bar", k(0.955, c * 0.6)), ("bg", "#ffffff".into()), ("ink", k(0.25, c)), ("dim", k(0.47, c)), ("line", k(0.86, c)), ("hov", k(0.945, c)), ("sel", k(0.875, a * 0.4)), ("acc", k(0.45, a)), ("onacc", "#ffffff".into()), ("bad", "#a92a1c".into()), ("fold", k(0.68, f))]
    }
}

/// One of the colours in use now, for what is not drawn with CSS.
pub fn color(name: &str) -> [f64; 3] {
    let v = vars(&config::get(|c| c.palette.clone()), dark());
    let s = &v.iter().find(|x| x.0 == name).unwrap().1;
    [1, 3, 5].map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap_or(0) as f64 / 255.)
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
    v.retain(|c| c.len() == 7 && c.starts_with('#') && c[1..].bytes().all(|b| b.is_ascii_hexdigit()));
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
    for (p, ..) in PALETTES {
        let v = vars(p, d);
        let g = |k| &v.iter().find(|x| x.0 == k).unwrap().1;
        s += &format!(".pal-{p}{{background:linear-gradient({0} 0%,{0} 34%,{1} 34%);border:1px solid {2};}}\n.pal-{p} box{{background:{3};border-radius:4px;}}\n", g("chrome"), g("bg"), g("line"), g("fold"));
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
    fn parse(s: &str) -> [f64; 3] {
        [1, 3, 5].map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap() as f64 / 255.)
    }
    #[test]
    fn every_scheme_is_readable() {
        for (p, ..) in PALETTES {
            for d in [false, true] {
                let v = vars(p, d);
                let g = |k| lum(parse(&v.iter().find(|x| x.0 == k).unwrap().1));
                for (a, b) in [("ink", "bg"), ("ink", "sel"), ("ink", "bar"), ("dim", "bg"), ("dim", "bar"), ("dim", "chrome"), ("acc", "bar"), ("onacc", "acc"), ("bg", "bad")] {
                    let (x, y) = (g(a), g(b));
                    let r = (x.max(y) + 0.05) / (x.min(y) + 0.05);
                    assert!(r >= 4.5, "{p} dark={d}: {a} on {b} is {r:.2}");
                }
            }
        }
    }
}
