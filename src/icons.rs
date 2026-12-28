//! Line icons and file icons. Drawn from paths, so they stay sharp at any
//! size and do not depend on the system's icon theme.

use crate::format::Kind;
use crate::theme;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{cairo, gdk, gio, glib, graphene, gsk};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

fn line(name: &str) -> &'static str {
    match name {
        "back" => "M15 5l-7 7 7 7",
        "fwd" => "M9 5l7 7-7 7",
        "up" => "M12 19V5M6 11l6-6 6 6",
        "down" => "M12 5v14M6 13l6 6 6-6",
        "plus" => "M12 5v14M5 12h14",
        "x" => "M6 6l12 12M18 6L6 18",
        "split" => "M3 5h18v14H3zM12 5v14",
        // to the other side: the arrow points where it lies
        "copy_r" => "M8 4h7v4M4 8h8v12H4zM15 14h6M18 11l3 3-3 3",
        "copy_l" => "M16 4H9v4M20 8h-8v12h8zM9 14H3M6 11l-3 3 3 3",
        "move_r" => "M12 8V4H4v16h8v-4M9 12h12M18 9l3 3-3 3",
        "move_l" => "M12 8V4h8v16h-8v-4M15 12H3M6 9l-3 3 3 3",
        "cols" => "M4 5h16v14H4zM9.500 5v14M14.500 5v14",
        "swap" => "M8 4L4 8l4 4M4 8h16M16 12l4 4-4 4M20 16H4",
        "space" => "M3 4h18v16H3zM13 4v16M13 13h8M3 14h10",
        "eye" => "M2 12c3-5 6.5-7 10-7s7 2 10 7c-3 5-6.5 7-10 7s-7-2-10-7zM12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6z",
        "search" => "M11 4a7 7 0 1 0 0 14 7 7 0 0 0 0-14zM20 20l-4-4",
        "home" => "M4 11l8-7 8 7v9h-5v-6H9v6H4z",
        "desktop" => "M3 5h18v11H3zM9 20h6M12 16v4",
        "documents" => "M6 3h8l4 4v14H6zM14 3v4h4M9 12h6M9 16h6",
        "downloads" => "M12 4v11M7 11l5 5 5-5M5 20h14",
        "pictures" => "M4 5h16v14H4zM4 16l5-5 4 4 3-3 4 4M15 8.500a.5.5 0 1 0 1 0 .5.5 0 1 0-1 0z",
        "music" => "M9 18V6l10-2v12M9 18a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0zM19 16a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0z",
        "videos" => "M4 6h11v12H4zM15 11l5-3v8l-5-3",
        "disk" => "M4 13l3-8h10l3 8v6H4zM4 13h16M15.500 16h1",
        "usb" => "M8 10h8v11H8zM10 10V4h4v6",
        "net" => "M4 4h16v6H4zM4 14h16v6H4zM7.500 7h1M7.500 17h1M12 10v4",
        "trash" => "M5 7h14M10 7V4h4v3M7 7l1 13h8l1-13M10 11v5M14 11v5",
        "folder" => "M3 6h6l2 2h10v11H3z",
        "nf" => "M3 6h6l2 2h10v11H3zM12 11v5M9.500 13.500h5",
        "mv" => "M3 6h6l2 2h10v11H3zM8 13.500h7M12.500 11l2.500 2.500-2.500 2.500",
        "cut" => "M8.500 8.500L20 19M8.500 15.500L20 5M6 4a2.500 2.500 0 1 0 0 5 2.500 2.500 0 0 0 0-5zM6 15a2.500 2.500 0 1 0 0 5 2.500 2.500 0 0 0 0-5z",
        "paste" => "M7 5H5v16h14V5h-2M9 3h6v4H9z",
        "undo" => "M8 5L4 9l4 4M4 9h10a5 5 0 0 1 0 10h-4",
        "redo" => "M16 5l4 4-4 4M20 9H10a5 5 0 0 0 0 10h4",
        "copy" => "M9 9h11v11H9zM5 15H4V4h11v1",
        "ren" => "M4 20l1-4L16 5l3 3L8 19zM14 7l3 3",
        "sort" => "M7 5v14M4 16l3 3 3-3M13 7h7M13 12h5M13 17h3",
        "icons" => "M4 4h6v6H4zM14 4h6v6h-6zM4 14h6v6H4zM14 14h6v6h-6z",
        "list" => "M4 6h5M4 12h5M4 18h5M14 6h6M14 12h6M14 18h6",
        "columns" => "M5 5v14M12 5v14M19 5v14",
        "details" => "M4 6h16M4 12h16M4 18h16",
        "info" => "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zM12 11v6M12 7v1",
        "ok" => "M5 12l5 5 9-10",
        "open" => "M14 4h6v6M20 4l-9 9M18 14v6H4V6h6",
        "term" => "M3 5h18v14H3zM7 10l3 2.500L7 15M12.500 15H16",
        "pin" => "M9 4h6l-1 6 3 3H7l3-3zM12 13v7",
        "link" => "M10 14l4-4M8 12l-2 2a3 3 0 0 0 4 4l2-2M16 12l2-2a3 3 0 0 0-4-4l-2 2",
        "set" => "M4 7h9M17 7h3M4 17h3M11 17h9M15 5a2 2 0 1 0 0 4 2 2 0 0 0 0-4zM9 15a2 2 0 1 0 0 4 2 2 0 0 0 0-4z",
        "head" => "M5 6h14M5 12h8M5 18h8",
        "drop" => "M12 4c3.200 4 5 6.600 5 9.200a5 5 0 0 1-10 0C7 10.600 8.800 8 12 4z",
        "cloud" => "M7 18a4 4 0 0 1-.5-8A6 6 0 0 1 18 9.500a4.300 4.300 0 0 1-.5 8.500z",
        "star" => "M12 4l2.400 5.200 5.600.6-4.200 3.800 1.200 5.600-5-2.900-5 2.900 1.200-5.600L4 9.800l5.600-.6z",
        "bolt" => "M13.500 3 5 14h6.500l-1 7L19 10h-6.500z",
        "heart" => "M12 19.500C6 15.500 4 12.500 4 9.500A4 4 0 0 1 12 8a4 4 0 0 1 8 1.500c0 3-2 6-8 10z",
        "book" => "M12 6c-2-1.500-5-2-8-1.500v13c3-.5 6 0 8 1.500 2-1.500 5-2 8-1.500v-13C17 4 14 4.500 12 6zM12 6v13",
        "brief" => "M4 8h16v11H4zM9 8V5h6v3M4 13h16",
        "camera" => "M4 8h4l1.500-3h5L16 8h4v11H4zM12 10a3.300 3.300 0 1 0 0 6.600 3.300 3.300 0 0 0 0-6.600z",
        "globe" => "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zM3 12h18M12 3c3 3 3 15 0 18M12 3c-3 3-3 15 0 18",
        "bookmark" => "M7 4h10v16l-5-4-5 4z",
        "box" => "M4 8l8-4 8 4v9l-8 4-8-4zM4 8l8 4 8-4M12 12v9",
        "people" => "M9 5a3 3 0 1 0 0 6 3 3 0 0 0 0-6zM3 19c0-3.500 2.500-5.500 6-5.500s6 2 6 5.500M16 6a2.800 2.800 0 0 1 0 5M17.500 14c2 .6 3.500 2.300 3.500 5",
        "chat" => "M4 5h16v11h-9l-4 4v-4H4z",
        "flag" => "M6 21V4M6 5h12l-2.500 4L18 13H6",
        "recent" | "clock" => "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zM12 7v5l3.500 2",
        "refresh" => "M19 12a7 7 0 1 1-2-5l2 2M19 4v5h-5",
        _ => name.strip_prefix("l/").and_then(crate::symbols::path).unwrap_or(""),
    }
}

fn surface(w: f64, h: f64, scale: f64, draw: impl FnOnce(&cairo::Context)) -> Option<gdk::Texture> {
    let (pw, ph) = ((w * scale).ceil() as i32, (h * scale).ceil() as i32);
    let mut s = cairo::ImageSurface::create(cairo::Format::ARgb32, pw.max(1), ph.max(1)).ok()?;
    {
        let cr = cairo::Context::new(&s).ok()?;
        cr.scale(scale, scale);
        draw(&cr);
    }
    let stride = s.stride() as usize;
    let b = glib::Bytes::from(&*s.data().ok()?);
    Some(gdk::MemoryTexture::new(pw.max(1), ph.max(1), gdk::MemoryFormat::B8g8r8a8Premultiplied, &b, stride).upcast())
}
/// GitHub's mark, as in their Octicons (MIT). It is only used on links to there.
const GITHUB: &str = "M10.226 17.284c-2.965-.36-5.054-2.493-5.054-5.256 0-1.123.404-2.336 1.078-3.144-.292-.741-.247-2.314.09-2.965.898-.112 2.111.36 2.83 1.01.853-.269 1.752-.404 2.853-.404 1.1 0 1.999.135 2.807.382.696-.629 1.932-1.1 2.83-.988.315.606.36 2.179.067 2.942.72.854 1.101 2 1.101 3.167 0 2.763-2.089 4.852-5.098 5.234.763.494 1.28 1.572 1.28 2.807v2.336c0 .674.561 1.056 1.235.786 4.066-1.55 7.255-5.615 7.255-10.646C23.5 6.188 18.334 1 11.978 1 5.62 1 .5 6.188.5 12.545c0 4.986 3.167 9.12 7.435 10.669.606.225 1.19-.18 1.19-.786V20.63a2.9 2.9 0 0 1-1.078.224c-1.483 0-2.359-.808-2.987-2.313-.247-.607-.517-.966-1.034-1.033-.27-.023-.359-.135-.359-.27 0-.27.45-.471.898-.471.652 0 1.213.404 1.797 1.235.45.651.921.943 1.483.943.561 0 .92-.202 1.437-.719.382-.381.674-.718.944-.943";
fn path(cr: &cairo::Context, d: &str) {
    if let Ok(p) = gsk::Path::parse(d) {
        p.to_cairo(cr);
    }
}
fn rgb(c: u32) -> [f64; 3] {
    [16, 8, 0].map(|s| (c >> s & 255) as f64 / 255.)
}
fn fill(cr: &cairo::Context, d: &str, c: [f64; 3]) {
    cr.new_path();
    path(cr, d);
    cr.set_source_rgb(c[0], c[1], c[2]);
    let _ = cr.fill();
}

const APP: &str = include_str!("../data/icons/io.github.idanbarir.Klasor.svg");
const APP_PLAIN: &str = include_str!("../data/icons/io.github.idanbarir.Klasor-symbolic.svg");
/// The colours of the folder in Klasor's icon: its back, from and to, and its
/// front, from, over and to.
const FIRST: [u32; 5] = [0x4d74d6, 0x5b369f, 0x7fb2ff, 0x6a7cf0, 0x8a4fd0];
fn shades(v: &str) -> [u32; 5] {
    match v {
        "gray" => [0x6f7f96, 0x454f63, 0xb4c0d2, 0x8c9ab1, 0x66738b],
        "petrol" => [0x1f8890, 0x0f5560, 0x6fcdd0, 0x35a3aa, 0x1c7682],
        "blue" => [0x2f74cf, 0x1d4596, 0x7cbcff, 0x4590f0, 0x2a62cc],
        "plum" => [0xa34f8a, 0x662c62, 0xe59fcb, 0xc06fa6, 0x8d4283],
        "olive" => [0x7f8a35, 0x525c1f, 0xc3cc78, 0x9ba64b, 0x6f7a2d],
        v => crate::theme::steps(v).unwrap_or(FIRST),
    }
}
fn plain_color(v: &str) -> Option<u32> {
    match v {
        "light" => Some(0xe4e7ec),
        "dark" => Some(0x2b2e33),
        _ => None,
    }
}
/// The file of Klasor's icon in another colour; none for the usual one.
pub fn app_svg(v: &str) -> Option<String> {
    if let Some(c) = plain_color(v) {
        // as much air around it as the other icons have
        return Some(APP_PLAIN.replace("#d3dae3", &format!("#{c:06x}")).replace("viewBox=\"0 0 16 16\"", "viewBox=\"-1 -1.5 18 18\"").replace("\"16\"", "\"128\""));
    }
    let to = shades(v);
    (to != FIRST).then(|| FIRST.iter().zip(to).fold(APP.to_string(), |s, (a, b)| s.replace(&format!("#{a:06x}"), &format!("#{b:06x}"))))
}
/// Klasor's own icon, the same as in data/icons; drawn here so that it shows
/// without an SVG loader.
pub fn logo(size: i32, scale: i32) -> gtk::Image {
    logo_in("", size, scale)
}
/// The same in another colour.
pub fn logo_in(v: &str, size: i32, scale: i32) -> gtk::Image {
    let t = surface(size as f64, size as f64, scale as f64, |cr| {
        let shapes = |svg: &'static str| svg.split(" d=\"").skip(1).filter_map(|s| s.split('"').next());
        if let Some(c) = plain_color(v) {
            cr.scale(size as f64 / 18., size as f64 / 18.);
            cr.translate(1., 1.5);
            cr.set_fill_rule(cairo::FillRule::EvenOdd);
            return shapes(APP_PLAIN).for_each(|d| fill(cr, d, rgb(c)));
        }
        cr.scale(size as f64 / 128., size as f64 / 128.);
        let c = shades(v);
        let fade = |d: &str, (x0, y0, x1, y1): (f64, f64, f64, f64), stops: &[(f64, u32)]| {
            let g = cairo::LinearGradient::new(x0, y0, x1, y1);
            stops.iter().for_each(|(at, c)| { let c = rgb(*c); g.add_color_stop_rgb(*at, c[0], c[1], c[2]) });
            cr.new_path();
            path(cr, d);
            let _ = cr.set_source(&g);
            let _ = cr.fill();
        };
        for (i, d) in shapes(APP).enumerate() {
            match i {
                0 => fade(d, (5., 19., 110., 111.), &[(0., c[0]), (1., c[1])]),
                1 => fill(cr, d, rgb(0xfffaf0)),
                2 => fade(d, (8., 53., 123., 111.), &[(0., c[2]), (0.5, c[3]), (1., c[4])]),
                _ => fill(cr, d, rgb(0xffc93c)),
            }
        }
    });
    let i = gtk::Image::from_paintable(t.as_ref());
    i.set_pixel_size(size);
    i
}
/// The QR code for donations, from the file that the project's page shows too.
pub fn lightning(size: i32, scale: i32) -> gtk::Image {
    let svg = include_str!("../data/lightning.svg");
    let part = |a: &str, z: &str| svg.split_once(a).and_then(|s| s.1.split_once(z)).map_or("", |s| s.0);
    let (across, d) = (part("viewBox=\"0 0 ", " ").parse().unwrap_or(1.), part("<path d=\"", "\""));
    let t = surface(size as f64, size as f64, scale as f64, |cr| {
        // dark on light in every look, or phones may not read it
        cr.set_source_rgb(1., 1., 1.);
        let _ = cr.paint();
        cr.set_antialias(cairo::Antialias::None);
        cr.scale(size as f64 / across, size as f64 / across);
        fill(cr, d, [0.; 3]);
    });
    let i = gtk::Image::from_paintable(t.as_ref());
    i.set_pixel_size(size);
    i
}
fn draw_folder(cr: &cairo::Context, vault: bool) {
    let c = theme::colors();
    fill(cr, "M5 14a4 4 0 0 1 4-4h15l6 7h25a4 4 0 0 1 4 4v29H5z", c.folder_back);
    fill(cr, "M5 25h54v25a4 4 0 0 1-4 4H9a4 4 0 0 1-4-4z", c.folder);
    if vault {
        let k = c.folder_back.map(|v| v * 0.55);
        cr.set_source_rgb(k[0], k[1], k[2]);
        cr.rectangle(23., 37., 18., 13.);
        let _ = cr.fill();
        path(cr, "M27 38v-4a5 5 0 0 1 10 0v4");
        cr.set_line_width(3.2);
        let _ = cr.stroke();
    }
}
fn draw_file(cr: &cairo::Context, kind: Kind, label: &str) {
    let dark = theme::dark();
    let (page, edge, fold) = if dark { (0xe2e5e7, 0x858f95, 0xb0b9be) } else { (0xf7f8f9, 0xa3adb3, 0xcdd4d8) };
    fill(cr, "M13 5h27l12 12v42H13z", rgb(page));
    let stroke = |d: &str, c: u32, w: f64| {
        cr.new_path();
        path(cr, d);
        let c = rgb(c);
        cr.set_source_rgb(c[0], c[1], c[2]);
        cr.set_line_width(w);
        let _ = cr.stroke();
    };
    stroke("M13 5h27l12 12v42H13z", edge, 1.5);
    fill(cr, "M40 5v12h12z", rgb(fold));
    if kind.key == "k_archive" {
        cr.set_dash(&[3., 3.], 0.);
        stroke("M31 8v26", kind.color, 4.);
        cr.set_dash(&[], 0.);
    } else {
        stroke("M20 23h25M20 29h20", edge, 2.);
    }
    if label.is_empty() {
        return;
    }
    let c = rgb(kind.color);
    cr.new_path();
    path(cr, "M10 36h36a3 3 0 0 1 3 3v10a3 3 0 0 1-3 3H10a3 3 0 0 1-3-3V39a3 3 0 0 1 3-3z");
    cr.set_source_rgb(c[0], c[1], c[2]);
    let _ = cr.fill();
    cr.select_font_face("sans-serif", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
    cr.set_font_size(12.);
    if let Ok(t) = cr.text_extents(label) {
        if t.width() > 36. {
            cr.set_font_size(12. * 36. / t.width());
        }
    }
    if let Ok(t) = cr.text_extents(label) {
        cr.move_to(28. - t.width() / 2. - t.x_bearing(), 44. - t.height() / 2. - t.y_bearing());
        cr.set_source_rgb(1., 1., 1.);
        let _ = cr.show_text(label);
    }
}

type Key = (String, u32, u32);
thread_local!(static CACHE: RefCell<HashMap<Key, gdk::Texture>> = RefCell::new(HashMap::new()));
fn cached(k: Key, make: impl FnOnce() -> Option<gdk::Texture>) -> Option<gdk::Texture> {
    if let Some(t) = CACHE.with_borrow(|c| c.get(&k).cloned()) {
        return Some(t);
    }
    let t = make()?;
    CACHE.with_borrow_mut(|c| {
        if c.len() > 600 {
            c.clear();
        }
        c.insert(k, t.clone())
    });
    Some(t)
}
/// Forget drawn icons, after a change of colours.
pub fn reset() {
    CACHE.with_borrow_mut(|c| c.clear());
}
fn px(w: &impl IsA<gtk::Widget>) -> f64 {
    w.native().and_then(|n| n.surface()).map_or(w.scale_factor() as f64, |s| s.scale())
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Glyph {
        pub name: RefCell<String>,
        pub size: Cell<i32>,
    }
    #[glib::object_subclass]
    impl ObjectSubclass for Glyph {
        const NAME: &'static str = "KlasorGlyph";
        type Type = super::Glyph;
        type ParentType = gtk::Widget;
        fn class_init(k: &mut Self::Class) {
            k.set_css_name("glyph");
            k.set_accessible_role(gtk::AccessibleRole::Presentation);
        }
    }
    impl ObjectImpl for Glyph {}
    impl WidgetImpl for Glyph {
        fn measure(&self, _: gtk::Orientation, _: i32) -> (i32, i32, i32, i32) {
            (self.size.get(), self.size.get(), -1, -1)
        }
        fn snapshot(&self, s: &gtk::Snapshot) {
            let (w, z) = (self.obj(), self.size.get() as f64);
            let (c, scale, name) = (w.color(), px(&*w), self.name.borrow());
            let argb = [c.alpha(), c.red(), c.green(), c.blue()].iter().fold(0u32, |a, v| a << 8 | (v * 255.).round() as u32);
            let t = cached((format!("-{name}"), argb, (z * scale * 100.) as u32), || {
                surface(z, z, scale, |cr| {
                    cr.scale(z / 24., z / 24.);
                    let mut c = [c.red(), c.green(), c.blue(), c.alpha()].map(|v| v as f64);
                    let mut width = 1.8;
                    if *name == "dot" {
                        cr.arc(12., 12., 7., 0., std::f64::consts::TAU);
                        cr.set_source_rgba(c[0], c[1], c[2], c[3]);
                        let _ = cr.fill();
                        return;
                    }
                    if *name == "github" {
                        path(cr, GITHUB);
                        cr.set_source_rgba(c[0], c[1], c[2], c[3]);
                        let _ = cr.fill();
                        return;
                    }
                    if let Some(n) = name.strip_prefix('+') {
                        // a folder in the given colour, with the symbol on it
                        let bright = c[0] * 0.3 + c[1] * 0.59 + c[2] * 0.11 > 0.62;
                        cr.set_source_rgba(c[0] * 0.72, c[1] * 0.72, c[2] * 0.72, c[3]);
                        path(cr, "M1 5.5A1.500 1.500 0 0 1 2.500 4h5.700L10.500 6.500H21.500A1.500 1.500 0 0 1 23 8v6H1z");
                        let _ = cr.fill();
                        cr.set_source_rgba(c[0], c[1], c[2], c[3]);
                        path(cr, "M1 8.300h22v11.700a1.500 1.500 0 0 1-1.500 1.500h-19A1.500 1.500 0 0 1 1 20z");
                        let _ = cr.fill();
                        c = if bright { [0.08, 0.1, 0.12, 1.] } else { [1.; 4] };
                        let k = 0.48;
                        cr.translate(12. - 12. * k, 14.900 - 12. * k);
                        cr.scale(k, k);
                        path(cr, line(n));
                        width = 2.3;
                    } else {
                        path(cr, line(&name));
                    }
                    cr.set_source_rgba(c[0], c[1], c[2], c[3]);
                    cr.set_line_width(width);
                    cr.set_line_cap(cairo::LineCap::Round);
                    cr.set_line_join(cairo::LineJoin::Round);
                    let _ = cr.stroke();
                })
            });
            if let Some(t) = t {
                let (x, y) = ((w.width() as f64 - z) / 2., (w.height() as f64 - z) / 2.);
                s.append_texture(&t, &graphene::Rect::new(x as f32, y as f32, t.width() as f32 / scale as f32, t.height() as f32 / scale as f32));
            }
        }
    }

    #[derive(Default)]
    pub struct FileIcon {
        pub size: Cell<i32>,
        pub dir: Cell<bool>,
        pub vault: Cell<bool>,
        pub what: RefCell<Option<(Kind, String)>>,
        pub thumb: RefCell<Option<gdk::Texture>>,
        pub app: RefCell<Option<gio::Icon>>,
    }
    #[glib::object_subclass]
    impl ObjectSubclass for FileIcon {
        const NAME: &'static str = "KlasorFileIcon";
        type Type = super::FileIcon;
        type ParentType = gtk::Widget;
        fn class_init(k: &mut Self::Class) {
            k.set_css_name("fileicon");
            k.set_accessible_role(gtk::AccessibleRole::Presentation);
        }
    }
    impl ObjectImpl for FileIcon {}
    impl WidgetImpl for FileIcon {
        fn measure(&self, _: gtk::Orientation, _: i32) -> (i32, i32, i32, i32) {
            (self.size.get(), self.size.get(), -1, -1)
        }
        fn snapshot(&self, s: &gtk::Snapshot) {
            let (w, z) = (self.obj(), self.size.get() as f64);
            let (x, y) = ((w.width() as f64 - z) / 2., (w.height() as f64 - z) / 2.);
            if let Some(t) = &*self.thumb.borrow() {
                // fitted, never enlarged
                let (tw, th) = (t.width() as f64, t.height() as f64);
                let k = (z / tw).min(z / th).min(1.);
                let (tw, th) = (tw * k, th * k);
                let r = graphene::Rect::new((x + (z - tw) / 2.) as f32, (y + (z - th) / 2.) as f32, tw as f32, th as f32);
                s.push_rounded_clip(&gsk::RoundedRect::from_rect(r, if z > 40. { 4. } else { 2. }));
                s.append_scaled_texture(t, gsk::ScalingFilter::Trilinear, &r);
                s.pop();
                return;
            }
            let scale = px(&*w);
            if let Some(i) = &*self.app.borrow() {
                let p = gtk::IconTheme::for_display(&w.display()).lookup_by_gicon(i, z as i32, scale.ceil() as i32, w.direction(), gtk::IconLookupFlags::empty());
                s.save();
                s.translate(&graphene::Point::new(x as f32, y as f32));
                p.snapshot(s, z, z);
                s.restore();
                return;
            }
            let what = self.what.borrow();
            let key = match &*what {
                _ if self.dir.get() => if self.vault.get() { "/lock" } else { "/" }.to_string(),
                Some((k, l)) => format!("{}{l}", k.key),
                None => return,
            };
            let t = cached((key, 0, (z * scale * 100.) as u32), || {
                surface(z, z, scale, |cr| {
                    cr.scale(z / 64., z / 64.);
                    match &*what {
                        Some((k, l)) if !self.dir.get() => draw_file(cr, *k, l),
                        _ => draw_folder(cr, self.vault.get()),
                    }
                })
            });
            if let Some(t) = t {
                s.append_texture(&t, &graphene::Rect::new(x as f32, y as f32, t.width() as f32 / scale as f32, t.height() as f32 / scale as f32));
            }
        }
    }
}

glib::wrapper! {
    pub struct Glyph(ObjectSubclass<imp::Glyph>) @extends gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}
/// Klasor's own icons that can be given to a list or a folder: those of the
/// sidebar, and a few more. The rest are in symbols.rs.
pub const PLACES: &[&str] = &["home", "recent", "desktop", "documents", "downloads", "pictures", "music", "videos", "folder", "disk", "usb", "net", "cloud", "trash"];
pub const CHOICE: &[&str] = &["folder", "cloud", "star", "heart", "bookmark", "flag", "book", "documents", "ren", "brief", "box", "people", "chat", "home", "globe", "camera", "pictures", "music", "videos", "clock", "disk", "net"];
/// A chosen icon; `None` when it is no longer there.
pub fn chosen(spec: &str, size: i32) -> Option<gtk::Widget> {
    if let Some(n) = spec.strip_prefix("glyph:") {
        // "+" puts it on a folder
        let plain = n.strip_prefix('+').unwrap_or(n);
        let known = plain == "dot" || plain.strip_prefix("l/").map_or(CHOICE.contains(&plain) || PLACES.contains(&plain), |l| crate::symbols::path(l).is_some());
        return known.then(|| Glyph::sized(n, size).upcast());
    }
    let i = gio::Icon::for_string(spec.strip_prefix("gicon:")?).ok()?;
    if let Some(f) = i.downcast_ref::<gio::FileIcon>() {
        if !f.file().path().is_some_and(|p| p.is_file()) {
            return None;
        }
    }
    if let (Some(t), Some(d)) = (i.downcast_ref::<gio::ThemedIcon>(), gdk::Display::default()) {
        let theme = gtk::IconTheme::for_display(&d);
        if !t.names().iter().any(|n| theme.has_icon(n)) {
            return None;
        }
    }
    let w = gtk::Image::from_gicon(&i);
    w.set_pixel_size(size);
    Some(w.upcast())
}
impl Glyph {
    pub fn new(name: &str) -> Self {
        Self::sized(name, 20)
    }
    pub fn sized(name: &str, size: i32) -> Self {
        let g: Self = glib::Object::new();
        g.imp().name.replace(name.into());
        g.imp().size.set(size);
        g.set_valign(gtk::Align::Center);
        g
    }
}
glib::wrapper! {
    pub struct FileIcon(ObjectSubclass<imp::FileIcon>) @extends gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}
impl FileIcon {
    pub fn new(size: i32) -> Self {
        let g: Self = glib::Object::new();
        g.imp().size.set(size);
        g.set_valign(gtk::Align::Center);
        g.set_halign(gtk::Align::Center);
        g
    }
    pub fn size(&self) -> i32 {
        self.imp().size.get()
    }
    pub fn set_size(&self, z: i32) {
        self.imp().size.set(z);
        self.queue_resize();
    }
    pub fn set_dir(&self) {
        let i = self.imp();
        i.dir.set(true);
        i.vault.set(false);
        i.thumb.take();
        i.app.take();
        self.queue_draw();
    }
    /// A folder with a lock on it.
    pub fn set_vault(&self) {
        self.set_dir();
        self.imp().vault.set(true);
    }
    pub fn set_file(&self, ext: &str, app: Option<gio::Icon>) {
        let i = self.imp();
        i.dir.set(false);
        i.thumb.take();
        i.app.replace(app);
        let label: String = ext.to_uppercase().chars().filter(|c| c.is_ascii_alphanumeric()).take(4).collect();
        i.what.replace(Some((crate::format::kind(ext), label)));
        self.queue_draw();
    }
    pub fn set_thumb(&self, t: gdk::Texture) {
        self.imp().thumb.replace(Some(t));
        self.queue_draw();
    }
}
