//! Which file has which tags. The names lie on the file itself, in the
//! attribute that other file managers use too, so they go along when it is
//! moved. An index of Klasor's own finds tagged files without a search, and
//! remembers the tags where the drive cannot, or when an app that saves a
//! file puts a new one in its place.

use crate::config::{self, Tag};
use crate::ops::Step;
use crate::{system, vault};
use std::collections::{BTreeMap, HashMap};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const ATTR: &std::ffi::CStr = c"user.xdg.tags";

/// What the file itself says; `None` if it says nothing.
fn on_file(p: &Path) -> Option<Vec<String>> {
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
    let get = |b: &mut Vec<u8>| {
        // SAFETY: valid strings, and a buffer of the size that is told.
        unsafe { libc::getxattr(c.as_ptr(), ATTR.as_ptr(), b.as_mut_ptr().cast(), b.len()) }
    };
    let mut b = vec![0u8; 4096];
    let mut n = get(&mut b);
    if n < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ERANGE) {
        // the most that Linux allows
        b.resize(1 << 16, 0);
        n = get(&mut b);
    }
    b.truncate(usize::try_from(n).ok()?);
    Some(split(&String::from_utf8_lossy(&b)))
}
fn split(s: &str) -> Vec<String> {
    s.split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect()
}
pub fn on_itself(p: &Path) -> bool {
    on_file(p).is_some()
}

#[derive(Default)]
struct Index {
    map: BTreeMap<PathBuf, Vec<String>>,
    stamp: Option<std::time::SystemTime>,
    changed: bool,
}
static INDEX: Mutex<Option<Index>> = Mutex::new(None);
fn index<R>(fresh: bool, f: impl FnOnce(&mut Index) -> R) -> R {
    let mut g = INDEX.lock().unwrap_or_else(|e| e.into_inner());
    // another Klasor process may have written it
    if g.as_ref().is_none_or(|i| fresh && !i.changed && i.stamp != config::marks_stamp()) {
        let map: HashMap<PathBuf, Vec<String>> = config::marks().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        *g = Some(Index { map: map.into_iter().collect(), stamp: config::marks_stamp(), changed: false });
    }
    f(g.as_mut().unwrap())
}
/// Writes the index down, if it changed.
pub fn save() {
    index(false, |i| if std::mem::take(&mut i.changed) {
        // JSON has no room for names that are not text; the files themselves know
        let m: BTreeMap<&str, &Vec<String>> = i.map.iter().filter_map(|(p, t)| Some((p.to_str()?, t))).collect();
        config::keep_marks(&serde_json::to_string(&m).unwrap());
        i.stamp = config::marks_stamp();
    });
}
fn trashed(p: &Path) -> bool {
    p.components().any(|c| c.as_os_str().as_bytes().starts_with(b".Trash")) || p.starts_with(gtk::glib::user_data_dir().join("Trash"))
}
/// The names as they are written, also of tags that Klasor does not have.
pub fn read(p: &Path, link: bool) -> Vec<String> {
    // a link has no attributes of its own, and servers have none at all
    let own = if link || system::is_far(p) { None } else { on_file(p) };
    index(false, |i| match own {
        None => i.map.get(p).cloned().unwrap_or_default(),
        Some(t) => {
            if i.map.get(p) != Some(&t) && !trashed(p) && !vault::inside(p) && (!t.is_empty() || i.map.contains_key(p)) {
                if t.is_empty() { i.map.remove(p); } else { i.map.insert(p.into(), t.clone()); }
                i.changed = true;
            }
            t
        }
    })
}
pub fn of(p: &Path) -> Vec<String> {
    read(p, p.is_symlink())
}
pub fn note(p: &Path, t: &[String]) {
    // the names in a vault are nobody's business; the files have their tags
    if vault::inside(p) {
        return;
    }
    index(true, |i| {
        if t.is_empty() { i.map.remove(p); } else { i.map.insert(p.into(), t.into()); }
        i.changed = true;
    });
}
/// The index goes along with what was moved, renamed or put in the trash.
pub fn follow(steps: &[Step]) {
    let to: HashMap<&Path, &Path> = steps.iter().filter_map(|s| match s {
        Step::Moved { from, to } => Some((&**from, &**to)),
        Step::Trashed { from, file } => Some((&**from, &**file)),
        _ => None,
    }).collect();
    if to.is_empty() {
        return;
    }
    index(true, |i| {
        let new = |p: &Path| p.ancestors().find_map(|a| Some((a, *to.get(a)?))).map(|(a, t)| p.strip_prefix(a).ok().filter(|r| !r.as_os_str().is_empty()).map_or(t.to_path_buf(), |r| t.join(r)));
        let went: Vec<_> = i.map.keys().filter_map(|p| Some((p.clone(), new(p)?))).collect();
        i.changed |= !went.is_empty();
        let went: Vec<_> = went.into_iter().filter_map(|(a, b)| Some((b, i.map.remove(&a)?))).filter(|x| !vault::inside(&x.0)).collect();
        i.map.extend(went);
    });
}

/// The tags there are, for work on another thread: name and former names.
#[derive(Clone)]
pub struct Known(Vec<(String, Vec<String>)>);
pub fn known() -> Known {
    config::get(|c| Known(c.tags.iter().map(|t| (t.name.clone(), t.was.clone())).collect()))
}
impl Known {
    /// What a written name is called now.
    fn now(&self, raw: &str) -> Option<&str> {
        let t = self.0.iter().find(|t| t.0 == raw).or_else(|| self.0.iter().find(|t| t.1.iter().any(|w| w == raw)))?;
        Some(&t.0)
    }
    pub fn has(&self, raw: &[String], name: &str) -> bool {
        raw.iter().any(|r| self.now(r) == Some(name))
    }
    /// The names after a tag is put on or taken off. Unknown ones stay.
    pub fn change(&self, raw: &[String], name: &str, on: bool) -> Vec<String> {
        let mut v: Vec<String> = vec![];
        for r in raw {
            let r = self.now(r).unwrap_or(r);
            if r != name && !v.iter().any(|x| x == r) {
                v.push(r.into());
            }
        }
        if on {
            v.push(name.into());
        }
        v
    }
    /// Tagged with all of these, by the index; `under` one folder or anywhere.
    pub fn files(&self, names: &[String], under: Option<&Path>) -> Vec<PathBuf> {
        index(true, |i| {
            // what left the trash for good leaves the index too
            let gone: Vec<_> = i.map.keys().filter(|p| trashed(p) && p.symlink_metadata().is_err()).cloned().collect();
            for p in gone {
                i.map.remove(&p);
                i.changed = true;
            }
            i.map.iter().filter(|(p, t)| names.iter().all(|n| self.has(t, n)) && under.is_none_or(|u| p.starts_with(u) && *p != u) && !trashed(p)).map(|(p, _)| p.clone()).collect()
        })
    }
}

/// The tags of an entry, in the user's order.
pub fn shown(raw: &[String]) -> Vec<Tag> {
    if raw.is_empty() {
        return vec![];
    }
    let k = known();
    config::get(|c| c.tags.iter().filter(|t| k.has(raw, &t.name)).cloned().collect())
}
pub fn words(raw: &[String]) -> String {
    shown(raw).iter().map(|t| crate::format::isolate(&t.label())).collect::<Vec<_>>().join(", ")
}
/// A name that can be written on a file, and in a search.
pub fn clean(s: &str) -> String {
    let s: String = s.chars().map(|c| if c == ',' || c == '/' || c.is_control() { ' ' } else { c }).collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ").trim_start_matches('#').trim().chars().take(40).collect::<String>().trim_end().into()
}

/// The list of files with this tag. Not a folder: nothing is there.
pub fn page(name: &str) -> PathBuf {
    format!("/klasor:tag:{name}").into()
}
pub fn of_page(p: &Path) -> Option<&str> {
    p.to_str()?.strip_prefix("/klasor:tag:")
}
pub fn get(name: &str) -> Option<Tag> {
    config::get(|c| c.tags.iter().find(|t| t.name == name).cloned())
}

/// "#urgent letter": the tags asked for, and what is left to look for in
/// names. `None` if there is no such tag, so that "#" can be found in names.
pub fn query(q: &str) -> Option<(Vec<String>, String)> {
    if !q.contains('#') {
        return None;
    }
    let all: Vec<(String, String)> = config::get(|c| c.tags.iter().map(|t| (t.label().to_lowercase(), t.name.clone())).collect());
    parse(q, &all)
}
fn parse(q: &str, all: &[(String, String)]) -> Option<(Vec<String>, String)> {
    let (mut names, mut left, mut q) = (vec![], vec![], q.trim().to_lowercase());
    while !q.is_empty() {
        let end = q.find(char::is_whitespace).unwrap_or(q.len());
        let mut used = end;
        if let Some(t) = q.strip_prefix('#') {
            // a tag's name may have spaces in it; the longest that fits
            let whole = all.iter().filter(|(l, _)| t.strip_prefix(l.as_str()).is_some_and(|r| r.is_empty() || r.starts_with(char::is_whitespace))).max_by_key(|x| x.0.len());
            let (l, n) = whole.or_else(|| all.iter().find(|(l, _)| end > 1 && l.starts_with(&t[..end - 1])))?;
            if whole.is_some() {
                used = 1 + l.len();
            }
            names.push(n.clone());
        } else {
            left.push(q[..end].to_string());
        }
        q = q[used..].trim_start().into();
    }
    (!names.is_empty()).then(|| (names, left.join(" ")))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }
    #[test]
    fn very_many_tags() {
        // not every drive has room for so much
        for d in ["/tmp", "/dev/shm", "."] {
            let Ok(f) = tempfile::NamedTempFile::new_in(d) else { continue };
            let all: Vec<String> = (0..900).map(|i| format!("tag {i}")).collect();
            let (v, c) = (all.join(","), std::ffi::CString::new(f.path().as_os_str().as_bytes()).unwrap());
            // SAFETY: valid strings, and the size of the text.
            if unsafe { libc::setxattr(c.as_ptr(), ATTR.as_ptr(), v.as_ptr().cast(), v.len(), 0) } == 0 {
                assert_eq!(on_file(f.path()), Some(all));
                eprintln!("checked in {d}");
            }
        }
    }
    #[test]
    fn names_change_and_unknown_ones_stay() {
        let k = Known(vec![("Urgent".into(), s(&["Important"])), ("Done".into(), vec![])]);
        assert_eq!(k.change(&s(&["Important", "other"]), "Done", true), s(&["Urgent", "other", "Done"]));
        assert_eq!(k.change(&s(&["Important", "other", "Urgent"]), "Urgent", false), s(&["other"]));
        assert!(k.has(&s(&["Important"]), "Urgent") && !k.has(&s(&["other"]), "other"));
        // a new tag that takes a name another one used to have
        let k = Known(vec![("Urgent".into(), s(&["Important"])), ("Important".into(), vec![])]);
        assert!(k.has(&s(&["Important"]), "Important") && !k.has(&s(&["Important"]), "Urgent"));
    }
    #[test]
    fn what_was_asked_for() {
        let all: Vec<_> = [("חשוב", "Important"), ("חשוב מאוד", "x"), ("done", "Done")].iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        let p = |q| parse(q, &all);
        assert_eq!(p("#חשוב דוח"), Some((s(&["Important"]), "דוח".into())));
        assert_eq!(p("דוח  #חשוב מאוד 2024 #DONE"), Some((s(&["x", "Done"]), "דוח 2024".into())));
        assert_eq!(p("#do"), Some((s(&["Done"]), String::new())), "while it is typed");
        assert_eq!((p("#1 song"), p("#"), p("c# notes")), (None, None, None));
    }
    #[test]
    fn names_fit_for_a_file() {
        assert_eq!(clean("  #לקוחות,  2024/25 \n"), "לקוחות 2024 25");
        assert_eq!(of_page(&page("a b")), Some("a b"));
    }
}
