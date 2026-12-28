//! Settings and the sidebar, kept in ~/.config/klasor/settings.json.
//! This is the only module that writes to disk.

use gtk::glib;
use serde::{Deserialize, Serialize};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(default)]
pub struct View {
    pub view: String,
    pub zoom: i32,
    pub sort: String,
    pub desc: bool,
    /// Headings in the list: "none", "day" or "type".
    pub group: String,
}
impl Default for View {
    fn default() -> Self {
        View { view: "details".into(), zoom: 64, sort: "name".into(), desc: false, group: "none".into() }
    }
}

/// One sidebar line: a heading (`heading` is set), a built-in place (`id`)
/// or a folder (`path`). A list is a heading and everything up to the next.
#[derive(Clone, Serialize, Deserialize, Default, PartialEq, Debug)]
#[serde(default)]
pub struct Side {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub heading: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// "glyph:NAME" for one of Klasor's own, "gicon:TEXT" for a system icon or picture.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// For headings: keep the colour off the heading / off the icons.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub plain_heading: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub plain_icons: bool,
    /// Switched off, but keeps its place, name and colour.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub off: bool,
}
impl Side {
    pub fn head(key: &str) -> Self {
        Side { heading: Some(key.into()), ..Default::default() }
    }
    pub fn place(id: &str) -> Self {
        Side { id: Some(id.into()), ..Default::default() }
    }
    pub fn folder(p: PathBuf) -> Self {
        Side { path: Some(p), ..Default::default() }
    }
}

/// A server the user keeps in the sidebar. Its password is never here: the
/// system's keyring has it, if the user asked for that.
#[derive(Clone, Serialize, Deserialize, Default, PartialEq, Debug)]
#[serde(default)]
pub struct Server {
    pub name: String,
    pub uri: String,
    /// Where its files were found the last time.
    pub path: Option<PathBuf>,
}

/// An action of the user's own in the right-click menu; own.rs knows the rest.
#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(default)]
pub struct Own {
    pub name: String,
    /// The command, with {file} and the like in it.
    pub run: String,
    pub icon: String,
    /// What it is for: "any", "files", "dirs", "here" for the open folder, a
    /// kind of file like "k_image", or "ends" for the endings below.
    pub on: String,
    pub ends: String,
    /// "wait" for its end, "open" an app and forget it, or "term" for a terminal.
    pub how: String,
    /// Ask before running it.
    pub ask: bool,
    pub off: bool,
}
impl Default for Own {
    fn default() -> Self {
        Own { name: String::new(), run: String::new(), icon: "l/zap".into(), on: "any".into(), ends: String::new(), how: "wait".into(), ask: false, off: false }
    }
}

/// A tag that files can have; tags.rs knows which.
#[derive(Clone, Serialize, Deserialize, Default, PartialEq, Debug)]
#[serde(default)]
pub struct Tag {
    /// As it is written on the files.
    pub name: String,
    /// A ready-made one that was not renamed is shown in the user's language.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// One of the theme's colours, or "#rrggbb".
    pub color: Option<String>,
    /// As in the sidebar; without one it is a dot.
    pub icon: Option<String>,
    /// Names it had before, for files that could not be reached then.
    pub was: Vec<String>,
    /// Not in the sidebar.
    pub off: bool,
}
impl Tag {
    pub fn label(&self) -> String {
        self.key.as_deref().map_or(self.name.clone(), |k| crate::i18n::tr(k).into())
    }
}
/// The ready-made ones: name, its text, colour and icon.
pub fn ready_tags() -> Vec<Tag> {
    [("Important", "tg_important", "red", "star"), ("To do", "tg_todo", "orange", "l/list-todo"), ("Waiting", "tg_waiting", "blue", "l/hourglass"), ("Done", "tg_done", "green", "l/check"), ("Personal", "tg_personal", "purple", "heart")]
        .map(|(n, k, c, i)| Tag { name: n.into(), key: Some(k.into()), color: Some(c.into()), icon: Some(format!("glyph:{i}")), ..Tag::default() })
        .into()
}

pub const SIDE_WIDTH: i32 = 206;

#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct Config {
    pub lang: String,
    pub mode: String,
    pub palette: String,
    pub text: i32,
    pub date: String,
    pub icons: String,
    pub click: String,
    pub slow_rename: bool,
    pub ask_trash: bool,
    pub terminal: String,
    pub info: bool,
    pub default_view: String,
    pub per_folder: bool,
    pub dirs_first: bool,
    pub hidden: bool,
    pub ext: bool,
    pub columns: BTreeMap<String, bool>,
    pub widths: BTreeMap<String, i32>,
    /// Every column of the table in the user's order, shown or not.
    pub column_order: Vec<String>,
    /// The hour beside the dates of the table.
    pub times: bool,
    pub menu_icons: bool,
    pub menu_keys: bool,
    pub menu: BTreeMap<String, bool>,
    pub views: BTreeMap<String, View>,
    pub side: Vec<Side>,
    pub size: (i32, i32),
    pub maximized: bool,
    pub keep_tabs: bool,
    pub side_width: i32,
    /// Where the file window was last, and its size.
    pub pick_dir: Option<PathBuf>,
    pub pick_size: (i32, i32),
    pub pick_info: bool,
    /// What opening an archive does: "extract" and go in, only
    /// "unpack", "look" inside, or "app".
    pub archives: String,
    /// The colour of Klasor's own icon: one of the schemes, "#rrggbb",
    /// "light", "dark", or none for the icon it came with.
    pub app_icon: String,
    /// The kind of archive made last.
    pub pack: String,
    /// The app that opened folders before Klasor did.
    pub files_before: Option<String>,
    /// The open tabs, and which of them is in front.
    pub tabs: Vec<PathBuf>,
    pub tab: usize,
    /// What stands beside each of them, where a tab is split.
    pub beside: Vec<Option<PathBuf>>,
    /// The search looks inside files, not at their names.
    pub search_inside: bool,
    /// Also finds words with a letter wrong, or in the other spelling.
    pub search_near: bool,
    /// The info panel while a tab is split.
    pub split_info: bool,
    /// Was the tour offered? Only a first use does not know.
    pub knows_tour: bool,
    /// The recent files were added to a sidebar from before 0.9.
    pub knows_recent: bool,
    /// Files moved to another drive are read back before the original goes.
    pub check_moves: bool,
    pub servers: Vec<Server>,
    /// The button that connects to a server, under the sidebar.
    pub server_button: bool,
    /// Quick look: play at once, and write a photo's details under it.
    pub look_play: bool,
    pub look_facts: bool,
    pub own: Vec<Own>,
    pub tags: Vec<Tag>,
    /// Tags beside the names of files.
    pub tag_marks: bool,
    /// The list of tags was added to a sidebar from before 0.15.
    pub knows_tags: bool,
    /// Folders that are vaults, for the sidebar.
    pub vaults: Vec<PathBuf>,
    /// How long an open one may stay unused before it locks: "30m", or "0".
    pub vault_idle: String,
    pub knows_vaults: bool,
    /// Says when there is a newer Klasor: the last one heard of, when that
    /// was asked, and one that the user does not want to hear about.
    pub news: bool,
    pub news_last: String,
    pub news_at: i64,
    pub news_skip: String,
}
impl Default for Config {
    fn default() -> Self {
        let on = |v: &[(&str, bool)]| v.iter().map(|(k, b)| (k.to_string(), *b)).collect();
        Config {
            lang: "en".into(),
            mode: "auto".into(),
            palette: "gray".into(),
            text: 15,
            date: "dmy".into(),
            icons: "label".into(),
            click: "double".into(),
            slow_rename: true,
            ask_trash: false,
            terminal: "auto".into(),
            info: true,
            default_view: "details".into(),
            per_folder: true,
            dirs_first: true,
            hidden: false,
            ext: true,
            columns: on(&[("modified", true), ("type", true), ("size", true), ("details", false)]),
            widths: BTreeMap::new(),
            column_order: vec![],
            times: true,
            menu_icons: true,
            menu_keys: true,
            menu: BTreeMap::new(),
            views: BTreeMap::new(),
            side: default_side(),
            size: (1240, 780),
            maximized: false,
            keep_tabs: true,
            side_width: SIDE_WIDTH,
            pick_dir: None,
            pick_size: (1000, 680),
            pick_info: false,
            archives: "extract".into(),
            app_icon: String::new(),
            pack: "zip".into(),
            files_before: None,
            tabs: vec![],
            tab: 0,
            beside: vec![],
            split_info: false,
            search_inside: false,
            search_near: true,
            knows_recent: false,
            knows_tour: false,
            check_moves: true,
            servers: vec![],
            server_button: true,
            look_play: true,
            look_facts: true,
            own: vec![],
            tags: ready_tags(),
            tag_marks: true,
            knows_tags: false,
            vaults: vec![],
            vault_idle: "30m".into(),
            knows_vaults: false,
            news: true,
            news_last: String::new(),
            news_at: 0,
            news_skip: String::new(),
        }
    }
}
impl Config {
    pub fn column(&self, k: &str) -> bool {
        self.columns.get(k).copied().unwrap_or(false)
    }
    pub fn menu_has(&self, k: &str) -> bool {
        self.menu.get(k).copied().unwrap_or(true)
    }
}

/// What the table can show, in the usual order.
pub const COLUMNS: &[&str] = &["name", "modified", "created", "accessed", "type", "extension", "size", "tags", "details", "location", "owner", "permissions"];
/// All of them in the user's order. One that the settings do not know yet
/// stands after the one it usually follows.
pub fn column_order(saved: &[String]) -> Vec<&'static str> {
    let mut v: Vec<&'static str> = vec![];
    for s in saved {
        if let Some(c) = COLUMNS.iter().find(|c| *c == s).filter(|c| !v.contains(c)) {
            v.push(c);
        }
    }
    for (i, c) in COLUMNS.iter().enumerate() {
        if !v.contains(c) {
            let at = COLUMNS[..i].iter().rev().find_map(|b| v.iter().position(|x| x == b)).map_or(0, |i| i + 1);
            v.insert(at, c);
        }
    }
    v
}
/// The user dragged the columns on show into this order; the hidden ones keep
/// their places between them.
pub fn reorder(all: &[&'static str], shown: &[String]) -> Vec<String> {
    let mut next = shown.iter();
    all.iter().map(|c| if shown.iter().any(|s| s == c) { next.next().unwrap().clone() } else { c.to_string() }).collect()
}

pub fn default_side() -> Vec<Side> {
    let mut v = vec![Side::head("my"), Side::head("places")];
    v.extend(["home", "recent", "desktop", "documents", "downloads", "pictures", "music", "videos"].map(Side::place));
    v.push(Side::head("drives"));
    v.extend(["disk", "mounts", "vaults", "trash"].map(Side::place));
    v.extend([Side::head("tags"), Side::place("tags")]);
    v
}

/// Shows or hides a built-in place. One that was taken out comes back after
/// the place it usually follows.
pub fn show_place(s: &mut Vec<Side>, id: &str, on: bool) {
    let is = |x: &Side, id: &str| x.id.as_deref() == Some(id);
    if id == "tags" {
        // their heading comes and goes with them, unless something else is under it
        if let Some(k) = s.iter().position(|x| x.heading.as_deref() == Some("tags")) {
            if on || s[k + 1..list_end(s, k)].iter().all(|x| x.off || is(x, id)) {
                s[k].off = !on;
            }
        }
    }
    if s.iter().any(|x| is(x, id)) {
        return s.iter_mut().filter(|x| is(x, id)).for_each(|x| x.off = !on);
    }
    if on {
        let all = default_side();
        let k = all.iter().position(|x| is(x, id)).unwrap_or(0);
        let before = all[..k].iter().rev().take_while(|x| x.heading.is_none()).find_map(|b| s.iter().position(|x| x.id == b.id));
        let head = || all[..k].iter().rev().find(|x| x.heading.is_some()).and_then(|h| s.iter().position(|x| x.heading == h.heading));
        let at = before.or_else(head).map_or(s.len(), |i| i + 1);
        s.insert(at, Side::place(id));
    }
}
pub fn has_place(s: &[Side], id: &str) -> bool {
    s.iter().any(|x| x.id.as_deref() == Some(id) && !x.off)
}

/// End of the list whose heading is at `k`.
pub fn list_end(s: &[Side], k: usize) -> usize {
    (k + 1..s.len()).find(|&i| s[i].heading.is_some()).unwrap_or(s.len())
}
/// Moves the whole list headed at `k` so that it starts where `at` is now.
pub fn move_list(s: &mut Vec<Side>, k: usize, at: usize) {
    let e = list_end(s, k);
    if at >= k && at <= e {
        return;
    }
    let block: Vec<_> = s.drain(k..e).collect();
    let at = if at > k { at - block.len() } else { at };
    s.splice(at..at, block);
}
/// Moves one entry so that it sits before what is now at `at`.
pub fn move_entry(s: &mut Vec<Side>, k: usize, at: usize) {
    let x = s.remove(k);
    s.insert(if at > k { at - 1 } else { at }, x);
}

thread_local! {
    static CFG: RefCell<Config> = RefCell::new(load());
    static SEEN: Cell<Stamp> = Cell::new(stamp());
}
type Stamp = Option<(std::time::SystemTime, u64, u64)>;
fn stamp() -> Stamp {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(file()).ok()?;
    Some((m.modified().ok()?, m.len(), m.ino()))
}
/// Reads the settings again if another Klasor process has written them.
pub fn refresh() {
    // the first use loads them anyway
    CFG.with(|_| ());
    let now = stamp();
    if now.is_some() && SEEN.replace(now) != now {
        CFG.set(load());
    }
}

fn file() -> PathBuf {
    glib::user_config_dir().join("klasor").join("settings.json")
}
fn load() -> Config {
    let f = file();
    let Ok(s) = std::fs::read_to_string(&f) else {
        // the first use
        return Config { lang: crate::i18n::of_system().into(), ..Config::default() };
    };
    serde_json::from_str(&s).map(updated).unwrap_or_else(|e| {
        eprintln!("klasor: {} is damaged ({e}); keeping a copy and starting fresh", f.display());
        let _ = std::fs::copy(&f, f.with_extension("damaged.json"));
        Config::default()
    })
}
/// Settings of an older version get what is new, once.
fn updated(mut c: Config) -> Config {
    c.knows_tour = true;
    if !c.knows_recent {
        c.knows_recent = true;
        if !c.side.iter().any(|s| s.id.as_deref() == Some("recent")) {
            show_place(&mut c.side, "recent", true);
        }
    }
    if !c.knows_vaults {
        c.knows_vaults = true;
        show_place(&mut c.side, "vaults", true);
    }
    if !c.knows_tags {
        c.knows_tags = true;
        if !c.side.iter().any(|s| s.id.as_deref() == Some("tags")) {
            c.side.extend([Side::head("tags"), Side::place("tags")]);
        }
    }
    c
}
/// Which file has which tags; tags.rs reads and fills it.
fn marks_file() -> Option<PathBuf> {
    // tests leave the user's own alone
    (!cfg!(test)).then(|| glib::user_data_dir().join("klasor").join("tags.json"))
}
pub fn marks() -> Option<String> {
    std::fs::read_to_string(marks_file()?).ok()
}
pub fn marks_stamp() -> Option<std::time::SystemTime> {
    std::fs::metadata(marks_file()?).ok()?.modified().ok()
}
pub fn keep_marks(s: &str) {
    if let Some(Err(e)) = marks_file().map(|f| swap_in(&f, s)) {
        eprintln!("klasor: could not save the tags: {e}");
    }
}
/// Written beside the old file and swapped in, so a crash cannot leave half a file.
fn swap_in(f: &std::path::Path, s: &str) -> std::io::Result<()> {
    // the window for choosing files is a process of its own, and saves too
    let tmp = f.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::create_dir_all(f.parent().unwrap())?;
    std::fs::write(&tmp, s).and_then(|_| std::fs::rename(&tmp, f)).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}
pub fn get<R>(f: impl FnOnce(&Config) -> R) -> R {
    CFG.with_borrow(f)
}
pub fn set<R>(f: impl FnOnce(&mut Config) -> R) -> R {
    refresh();
    let r = CFG.with_borrow_mut(f);
    save();
    SEEN.set(stamp());
    r
}
/// A change that is still going on; `set` writes it down when it ends.
pub fn with(f: impl FnOnce(&mut Config)) {
    CFG.with_borrow_mut(f)
}
/// Keeps a copy of a picture chosen as an icon, so that it does not vanish
/// with the original.
pub fn keep_icon(p: &std::path::Path) -> Option<PathBuf> {
    let b = std::fs::read(p).ok().filter(|b| b.len() < 8 << 20)?;
    let sum = glib::compute_checksum_for_data(glib::ChecksumType::Md5, &b)?;
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("png").to_lowercase();
    let dir = glib::user_config_dir().join("klasor").join("icons");
    let to = dir.join(format!("{sum}.{ext}"));
    std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&to, b)).ok()?;
    Some(to)
}
fn save() {
    let secret = |k: &str| crate::vault::inside(std::path::Path::new(k));
    let s = get(|c| if c.views.keys().any(|k| secret(k)) {
        // names of folders in a vault stay in it
        let mut c = c.clone();
        c.views.retain(|k, _| !secret(k));
        serde_json::to_string_pretty(&c).unwrap()
    } else {
        serde_json::to_string_pretty(c).unwrap()
    });
    if let Err(e) = swap_in(&file(), &s) {
        eprintln!("klasor: could not save settings: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ids(s: &[Side]) -> String {
        s.iter().map(|x| x.heading.clone().map(|h| h.to_uppercase()).or(x.id.clone()).unwrap_or("?".into())).collect::<Vec<_>>().join(" ")
    }
    fn sample() -> Vec<Side> {
        vec![Side::head("a"), Side::place("1"), Side::place("2"), Side::head("b"), Side::place("3"), Side::head("c")]
    }
    #[test]
    fn lists_move_as_a_block() {
        let mut s = sample();
        move_list(&mut s, 0, 5);
        assert_eq!(ids(&s), "B 3 A 1 2 C");
        move_list(&mut s, 2, 0);
        assert_eq!(ids(&s), "A 1 2 B 3 C");
        move_list(&mut s, 0, 6);
        assert_eq!(ids(&s), "B 3 C A 1 2");
        move_list(&mut s, 3, 4);
        assert_eq!(ids(&s), "B 3 C A 1 2");
    }
    #[test]
    fn entries_move_anywhere() {
        let mut s = sample();
        move_entry(&mut s, 1, 5);
        assert_eq!(ids(&s), "A 2 B 3 1 C");
        move_entry(&mut s, 4, 0);
        assert_eq!(ids(&s), "1 A 2 B 3 C");
        move_entry(&mut s, 0, 6);
        assert_eq!(ids(&s), "A 2 B 3 C 1");
    }
    #[test]
    fn columns_keep_the_users_order() {
        assert_eq!(column_order(&[]), COLUMNS);
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let o = column_order(&s(&["name", "size", "nonsense", "size", "modified"]));
        assert_eq!(o.len(), COLUMNS.len());
        assert_eq!(&o[..5], ["name", "size", "tags", "details", "location"]);
        let r = reorder(COLUMNS, &s(&["name", "size", "modified", "type"]));
        assert_eq!(&r[..7], ["name", "size", "created", "accessed", "modified", "extension", "type"]);
        assert_eq!(column_order(&r), r);
    }
    #[test]
    fn places_hide_and_come_back() {
        let mut s = default_side();
        s.iter_mut().find(|x| x.id.as_deref() == Some("music")).unwrap().label = Some("שירים".into());
        let all = s.clone();
        show_place(&mut s, "music", false);
        assert!(!has_place(&s, "music") && has_place(&s, "videos"));
        show_place(&mut s, "music", true);
        assert_eq!(s, all, "with its name and place");
        // taken out altogether by an older version
        let order = ids(&s);
        s.retain(|x| x.id.as_deref() != Some("home") && x.id.as_deref() != Some("trash"));
        show_place(&mut s, "home", true);
        show_place(&mut s, "trash", true);
        assert_eq!(ids(&s), order);
        s.clear();
        show_place(&mut s, "trash", true);
        assert_eq!(ids(&s), "trash");
    }
    #[test]
    fn recent_files_join_old_settings_once() {
        let old = r#"{"side":[{"heading":"mine"},{"id":"home"},{"id":"music"}]}"#;
        let c = updated(serde_json::from_str(old).unwrap());
        assert_eq!(ids(&c.side), "MINE home recent music vaults TAGS tags");
        let mut c: Config = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        c.side.retain(|x| x.id.as_deref() != Some("recent"));
        assert_eq!(ids(&updated(c).side), "MINE home music vaults TAGS tags", "not again after it was taken out");
    }
    #[test]
    fn old_or_partial_settings_still_load() {
        let c: Config = serde_json::from_str(r#"{"lang":"he","unknown":1,"side":[{"heading":"x"}]}"#).unwrap();
        assert_eq!((c.lang.as_str(), c.text, c.side.len()), ("he", 15, 1));
    }
}
