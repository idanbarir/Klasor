//! The user's own actions in the right-click menu: a command, and the files
//! it is for. File names never become part of the command's text; they are
//! handed over beside it, so that no name can be read as a command.

use crate::config::{self, Own};
use crate::files::Entry;
use crate::format;
use crate::i18n::{tr, trn};
use crate::ops::{free_name, Fault, Ops, Risk, Step};
use crate::system;
use crate::ui::*;
use crate::window::Win;
use crate::work::{self, Report};
use gtk::glib;
use gtk::prelude::*;
use std::cell::RefCell;
use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// What an action can be for, and the name of each choice.
const FOR: &[(&str, &str)] = &[
    ("any", "ow_any"),
    ("files", "ow_files"),
    ("dirs", "ow_dirs"),
    ("here", "ow_here"),
    ("k_image", "ow_images"),
    ("k_video", "ow_videos"),
    ("k_audio", "ow_sound"),
    ("k_pdf", "ow_pdf"),
    ("k_doc", "ow_docs"),
    ("ends", "ow_ends"),
];
const HOW: &[(&str, &str)] = &[("wait", "ow_wait"), ("open", "ow_open"), ("term", "ow_term")];
const ICONS: &[&str] = &["l/zap", "l/wand-sparkles", "l/image", "l/scaling", "l/file-text", "l/files", "music", "l/video", "l/hash", "l/mail", "l/printer", "l/send", "l/code", "l/star", "l/heart", "l/settings"];
const OFFICE: &str = "docx doc odt rtf xlsx xls ods pptx ppt odp";
/// Ready ones: name, for what, endings, command, how, icon, and the program it needs.
const READY: &[(&str, &str, &str, &str, &str, &str, &str)] = &[
    ("or_jpg", "k_image", "", "convert {file} {new.jpg}", "wait", "l/image", "convert"),
    ("or_half", "k_image", "", "convert {file} -resize 50% {new.jpg}", "wait", "l/scaling", "convert"),
    ("or_pdf", "ends", OFFICE, "d=$(mktemp -d) && soffice --headless --convert-to pdf --outdir \"$d\" {file} && mv -n \"$d\"/*.pdf {new.pdf}", "wait", "l/file-text", "soffice"),
    ("or_merge", "k_pdf", "", "pdfunite {files} {new.pdf}", "wait", "l/files", "pdfunite"),
    ("or_text", "k_pdf", "", "pdftotext {file} {new.txt}", "wait", "l/file-text", "pdftotext"),
    ("or_small", "k_pdf", "", "gs -q -sDEVICE=pdfwrite -dPDFSETTINGS=/ebook -dNOPAUSE -dBATCH -o {new.pdf} {file}", "wait", "l/scaling", "gs"),
    ("or_mp3", "k_video", "", "ffmpeg -n -i {file} -vn {new.mp3}", "wait", "music", "ffmpeg"),
    ("or_sum", "files", "", "sha256sum {files}", "term", "l/hash", "sha256sum"),
];
/// More than these go into a menu of their own.
const INLINE: usize = 5;

// ---- the command ----

/// A command made ready for the shell.
#[derive(Debug, PartialEq)]
struct Script {
    text: String,
    /// The endings of the new files it asks for.
    new: Vec<String>,
    /// Once for each file, not once for all of them.
    each: bool,
}
/// Every {word} becomes a variable, quoted to suit the place where it stands.
fn script(run: &str) -> Script {
    let (mut body, mut new, mut each) = (String::new(), vec![], false);
    // where we are: 'n' is plain text, '"' is inside quotes, '`' is a command
    // within a command; brackets nest
    let mut at = vec!['n'];
    let mut single = false;
    let mut rest = run;
    while let Some(c) = rest.chars().next() {
        let word = rest.strip_prefix('{').and_then(|r| r.split_once('}')).map(|x| x.0);
        let var = word.and_then(|w| Some(match w {
            "file" | "name" | "ext" => {
                each = true;
                format!("${{KL_{}}}", w.to_uppercase())
            }
            "folder" => "${KL_FOLDER}".into(),
            "files" => "$@".into(),
            _ => {
                let e = w.strip_prefix("new.").filter(|e| !e.is_empty() && e.len() < 20 && e.chars().all(|c| c.is_ascii_alphanumeric()))?;
                let i = new.iter().position(|n| n == e).unwrap_or_else(|| {
                    new.push(e.to_string());
                    new.len() - 1
                });
                format!("${{KL_NEW{i}}}")
            }
        }));
        if let (Some(v), Some(w)) = (var, word) {
            body.push_str(&match (single, at.last()) {
                (true, _) => format!("'\"{v}\"'"),
                (_, Some('"')) => v,
                _ => format!("\"{v}\""),
            });
            rest = &rest[w.len() + 2..];
            continue;
        }
        body.push(c);
        rest = &rest[c.len_utf8()..];
        if single {
            single = c != '\'';
            continue;
        }
        let quoted = at.last() == Some(&'"');
        match c {
            '\\' => {
                if let Some(n) = rest.chars().next() {
                    body.push(n);
                    rest = &rest[n.len_utf8()..];
                }
            }
            '\'' if !quoted => single = true,
            '"' if quoted => {
                at.pop();
            }
            '"' => at.push('"'),
            '$' if rest.starts_with('(') => {
                body.push('(');
                rest = &rest[1..];
                at.push('n');
            }
            '(' if !quoted => at.push('n'),
            ')' if at.last() == Some(&'n') && at.len() > 1 => {
                at.pop();
            }
            '`' if at.last() == Some(&'`') => {
                at.pop();
            }
            '`' => at.push('`'),
            _ => {}
        }
    }
    let mut head = String::from("KL_FILE=$1 KL_NAME=$2 KL_EXT=$3 KL_FOLDER=$4");
    for i in 0..new.len() {
        head += &format!(" KL_NEW{i}=${{{}}}", i + 5);
    }
    Script { text: format!("{head}; shift {}\n{body}", new.len() + 4), new, each }
}
/// What the shell says about a command it cannot read.
fn mistake(run: &str) -> bool {
    Command::new("sh").args(["-n", "-c"]).arg(script(run).text).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| !s.success())
}
/// One run of the command: where, with what beside it, and the new files.
struct Round {
    dir: PathBuf,
    args: Vec<OsString>,
    new: Vec<PathBuf>,
    about: PathBuf,
}
/// `took` are names given to earlier rounds that may not exist yet.
fn round(s: &Script, all: &[PathBuf], one: &Path, here: bool, took: &mut Vec<PathBuf>) -> Round {
    let dir = if here { one } else { one.parent().unwrap_or(one) };
    let full = one.file_name().unwrap_or(OsStr::new("")).to_os_string();
    let (name, ext) = match full.to_str().filter(|_| !one.is_dir()).map(format::split_ext) {
        Some((n, e)) => (OsString::from(n), OsString::from(e)),
        None => (full, OsString::new()),
    };
    let new: Vec<PathBuf> = s.new.iter().map(|e| {
        let mut n = name.clone();
        n.push(format!(".{e}"));
        let mut p = free_name(dir, &n, false);
        let mut k = 2;
        while took.contains(&p) {
            let mut n = name.clone();
            n.push(format!(" ({k}).{e}"));
            p = free_name(dir, &n, false);
            k += 1;
        }
        took.push(p.clone());
        p
    }).collect();
    let mut args: Vec<OsString> = vec![one.into(), name, ext, dir.into()];
    args.extend(new.iter().map(|p| p.clone().into_os_string()));
    args.extend(all.iter().map(|p| p.clone().into_os_string()));
    Round { dir: dir.into(), args, new, about: one.into() }
}
fn rounds(s: &Script, all: &[PathBuf], here: bool) -> Vec<Round> {
    let mut took = vec![];
    let first = &all[..all.len().min(1)];
    (if s.each { all } else { first }).iter().map(|p| round(s, all, p, here, &mut took)).collect()
}
fn command(s: &Script, r: &Round) -> Command {
    let mut c = Command::new("sh");
    // a group of its own, so that all it starts can be stopped with it
    c.arg("-c").arg(&s.text).arg("klasor").args(&r.args).current_dir(&r.dir).process_group(0).stdin(Stdio::null()).stdout(Stdio::null());
    c
}
/// Runs one round to its end, unless it is stopped.
fn wait(s: &Script, r: &Round, stop: &dyn Fn() -> bool) -> Result<(), Fault> {
    let mut ch = command(s, r).stderr(Stdio::piped()).spawn()?;
    let mut err = ch.stderr.take();
    // the last words are the ones that say what went wrong
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let (mut last, mut b) = (vec![], [0u8; 4096]);
        while let Some(n) = err.as_mut().and_then(|e| e.read(&mut b).ok()).filter(|n| *n > 0) {
            last.extend_from_slice(&b[..n]);
            let cut = last.len().saturating_sub(2000);
            last.drain(..cut);
        }
        let _ = tx.send(last);
    });
    let group = -(ch.id() as i32);
    let mut asked: Option<Instant> = None;
    let end = loop {
        if let Some(x) = ch.try_wait()? {
            break x;
        }
        if stop() {
            let sig = match asked {
                None => Some(libc::SIGTERM),
                Some(t) if t.elapsed() > Duration::from_secs(2) => Some(libc::SIGKILL),
                _ => None,
            };
            if let Some(sig) = sig {
                asked.get_or_insert_with(Instant::now);
                // SAFETY: a plain system call; the group is the child's own, and
                // the child has not been waited for yet.
                unsafe { libc::kill(group, sig) };
            }
        }
        std::thread::sleep(Duration::from_millis(40));
    };
    if asked.is_some() {
        return Err(Fault::Stopped);
    }
    if end.success() {
        return Ok(());
    }
    let last = rx.recv_timeout(Duration::from_millis(500)).unwrap_or_default();
    let last = String::from_utf8_lossy(&last);
    let lines: Vec<&str> = last.lines().map(|l| l.trim()).filter(|l| !l.is_empty()).collect();
    let text = lines[lines.len().saturating_sub(3)..].join("\n");
    Err(Fault::Command(if text.is_empty() { format!("exit {}", end.code().unwrap_or(-1)) } else { text.chars().take(400).collect() }))
}
/// All rounds in one text, for a terminal: each is written out with quotes.
fn written(s: &Script, v: &[Round], end: &str) -> OsString {
    let mut t = OsString::new();
    for r in v {
        t.push("(cd ");
        t.push(glib::shell_quote(&r.dir));
        t.push(" && exec sh -c ");
        t.push(glib::shell_quote(&s.text));
        t.push(" klasor");
        for a in &r.args {
            t.push(" ");
            t.push(glib::shell_quote(a));
        }
        t.push(")\n");
    }
    t.push("printf '\\n%s' ");
    t.push(glib::shell_quote(end));
    t.push("; read -r _\n");
    t
}

// ---- in the menu ----

fn fits(o: &Own, v: &[Entry]) -> bool {
    let ends: Vec<String> = o.ends.split([' ', ',', ';']).map(|e| e.trim_start_matches(['*', '.']).to_lowercase()).filter(|e| !e.is_empty()).collect();
    !o.off && !v.is_empty() && v.iter().all(|e| match o.on.as_str() {
        "any" => true,
        "files" => !e.is_dir,
        "dirs" => e.is_dir,
        "ends" => !e.is_dir && ends.contains(&e.ext()),
        k => !e.is_dir && format::kind(&e.ext()).key == k,
    })
}
/// The lines for these files, or for the folder that is open.
pub fn rows(w: &Rc<Win>, at: &gtk::Widget, x: f64, y: f64, v: &[Entry], here: bool) -> Vec<Row> {
    let all: Vec<Own> = config::get(|c| c.own.iter().filter(|o| if here { !o.off && matches!(o.on.as_str(), "here" | "dirs") } else { fits(o, v) }).cloned().collect());
    let p: Vec<PathBuf> = v.iter().map(|e| e.path.clone()).collect();
    let mut r: Vec<Row> = all.into_iter().map(|o| {
        let (w, p) = (w.clone(), p.clone());
        Row::Do { icon: o.icon.clone(), text: o.name.clone(), key: "", on: true, act: Rc::new(move || ask(&w, &o, p.clone(), here)) }
    }).collect();
    if r.len() > INLINE {
        // here is the place to learn that they can be changed
        let w = w.clone();
        r.push(Row::Sep);
        r.push(item("set", tr("ow_set"), "", move || crate::dialogs::settings(&w, "s_own")));
        let (at, more) = (at.clone(), RefCell::new(Some(std::mem::take(&mut r))));
        r.push(item("l/zap", format!("{}…", tr("s_own")), "", move || if let Some(m) = more.take() { menu(&at, x, y, m) }));
    }
    if !r.is_empty() {
        r.insert(0, Row::Sep);
    }
    r
}
fn ask(w: &Rc<Win>, o: &Own, p: Vec<PathBuf>, here: bool) {
    let ops = Ops::user();
    // in an open folder it is the things inside it that matter
    let risky = p.iter().any(|p| ops.risk(&if here { p.join("x") } else { p.clone() }) == Risk::Never);
    if !o.ask && !risky {
        return go(w, o, p, here);
    }
    let what = match &p[..] {
        [x] => format::isolate(&x.file_name().map_or("/".into(), |n| n.to_string_lossy())),
        _ => crate::i18n::count("item1", "items", p.len()),
    };
    let d = Dialog::ask(&w.window, &trn("ow_ask", format::isolate(&o.name)), &trn(if risky { "ow_ask_system" } else { "ow_ask_note" }, what));
    let (w, o) = (w.clone(), o.clone());
    d.go(tr("cancel"), || {});
    d.button(tr("ow_go"), "", move || go(&w, &o, p.clone(), here));
    d.window.present();
}
fn go(w: &Rc<Win>, o: &Own, p: Vec<PathBuf>, here: bool) {
    let s = script(&o.run);
    let v = rounds(&s, &p, here);
    let Some(first) = v.first() else { return };
    match o.how.as_str() {
        "term" => {
            let want = config::get(|c| c.terminal.clone());
            if !system::terminal_run(&first.dir, &want, &written(&s, &v, tr("ow_enter"))) {
                w.toast(tr("no_terminal"));
            }
        }
        "open" => {
            for r in v {
                let (tx, rx) = async_channel::bounded(1);
                let since = Instant::now();
                match command(&s, &r).stderr(Stdio::null()).spawn() {
                    Ok(mut ch) => {
                        std::thread::spawn(move || tx.send_blocking(ch.wait().is_ok_and(|s| s.success())));
                    }
                    Err(_) => {
                        let _ = tx.try_send(false);
                    }
                }
                let (w, name) = (w.clone(), o.name.clone());
                glib::spawn_future_local(async move {
                    // an app that was used for a while did open
                    if rx.recv().await == Ok(false) && since.elapsed() < Duration::from_secs(5) {
                        w.toast(&trn("ow_failed", format::isolate(&name)));
                    }
                });
            }
        }
        _ => {
            let (name, dir) = (o.name.clone(), first.dir.clone());
            work::run(w, name.clone(), |_| 0, move |_, j, _| {
                let mut r = Report::default();
                for x in v {
                    let end = wait(&s, &x, &|| j.stop.load(Ordering::Relaxed));
                    // also what a command left behind when it failed can be taken back
                    r.steps.extend(x.new.into_iter().filter(|p| crate::ops::exists(p)).map(|path| Step::Made { path }));
                    if let Err(e) = end {
                        let stopped = matches!(e, Fault::Stopped);
                        r.bad.push((x.about, e));
                        if stopped {
                            break;
                        }
                    }
                }
                r
            }, move |w, r| work::own_done(w, &name, &dir, r));
        }
    }
}

// ---- running a program itself ----

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Runs {
    /// By itself: an AppImage or a program.
    Alone,
    /// A script, whose words belong in a terminal.
    Script,
}
/// Can this file be run, and is that allowed?
pub fn runs(e: &Entry) -> Option<Runs> {
    use std::os::unix::fs::PermissionsExt;
    if e.is_dir || system::is_far(&e.path) || e.path.metadata().ok()?.permissions().mode() & 0o100 == 0 {
        return None;
    }
    kind_of(&e.path)
}
fn kind_of(p: &Path) -> Option<Runs> {
    let mut b = [0u8; 18];
    let n = std::fs::File::open(p).ok()?.read(&mut b).ok()?;
    match &b[..n] {
        [b'#', b'!', ..] => Some(Runs::Script),
        // a library is a program of its own kind only by its name
        [0x7f, b'E', b'L', b'F', ..] if !p.to_string_lossy().contains(".so") => Some(Runs::Alone),
        _ => None,
    }
}
pub fn start(w: &Rc<Win>, p: &Path) {
    let how = if kind_of(p) == Some(Runs::Script) { "term" } else { "open" };
    let name = p.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
    go(w, &Own { name, run: "exec {file}".into(), how: how.into(), ..Default::default() }, vec![p.into()], false)
}
/// An AppImage as it was downloaded may not run yet.
pub fn allow(w: &Rc<Win>, p: &Path) {
    let name = p.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
    let d = Dialog::ask(&w.window, &trn("ow_allow", format::isolate(&name)), tr("ow_allow_note"));
    let (w, p) = (w.clone(), p.to_path_buf());
    d.go(tr("cancel"), || {});
    d.button(tr("ow_allow_go"), "", move || {
        let q = p.clone();
        work::set_modes(&w, p.clone(), crate::ops::Grant { run: Some(true), ..Default::default() }, false, move |w| start(w, &q));
    });
    d.window.present();
}

// ---- making them ----

/// What can be added: the ready ones, and an empty one.
pub fn add_menu(at: &impl IsA<gtk::Widget>, parent: &gtk::Window, then: impl Fn() + Clone + 'static) {
    let mut r = vec![];
    let open = |o: Own| {
        let (p, t) = (parent.clone(), then.clone());
        move || edit(&p, None, o.clone(), t.clone())
    };
    r.push(item("plus", tr("ow_blank"), "", open(Own::default())));
    r.push(Row::Sep);
    r.push(Row::Head(tr("ow_ready").into()));
    for (name, on, ends, run, how, icon, needs) in READY {
        let have = glib::find_program_in_path(needs).is_some();
        let o = Own { name: tr(name).into(), run: (*run).into(), icon: (*icon).into(), on: (*on).into(), ends: (*ends).into(), how: (*how).into(), ..Default::default() };
        let text = if have { tr(name).to_string() } else { format!("{} ({})", tr(name), trn("ow_needs", format::ltr(needs))) };
        r.push(item_if(have, icon, text, "", open(o)));
    }
    menu_under(at, r);
}
/// Asks for all there is to an action; `at` is its place in the list, if it
/// is there already.
pub fn edit(parent: &gtk::Window, at: Option<usize>, o: Own, then: impl Fn() + 'static) {
    let d = Dialog::new(parent, tr(if at.is_some() { "ow_edit" } else { "ow_new" }), 600);
    let head = |t: &str| {
        let l = css(label(tr(t)), "bold");
        l.set_margin_top(6);
        d.body.append(&l);
    };
    let entry = |text: &str, name: &str| {
        let e = gtk::Entry::new();
        e.set_text(text);
        e.set_activates_default(true);
        describe(&e, tr(name));
        e
    };
    head("ow_name");
    let name = entry(&o.name, "ow_name");
    d.body.append(&field(&name));
    head("ow_run");
    let run = entry(&o.run, "ow_run");
    // a command is written from left to right in every language
    let ltr = |e: &gtk::Entry| {
        e.set_direction(gtk::TextDirection::Ltr);
        EntryExt::set_alignment(e, 0.);
    };
    ltr(&run);
    run.add_css_class("monospace");
    d.body.append(&field(&run));
    let parts = hbox(6);
    parts.append(&css(label(tr("rn_put")), "dim"));
    for (word, k) in [("{file}", "ow_p_file"), ("{files}", "ow_p_files"), ("{name}", "ow_p_name"), ("{folder}", "ow_p_folder"), ("{new.jpg}", "ow_p_new")] {
        let e = run.clone();
        let b = css(button("", Some(tr(k)), "", move || {
            let mut p = e.position();
            e.delete_selection();
            p = p.min(e.text().chars().count() as i32);
            e.insert_text(word, &mut p);
            e.grab_focus_without_selecting();
            e.set_position(p);
        }), "seg");
        b.set_tooltip_text(Some(&format!("{}\n{}", format::ltr(word), tr(&format!("{k}_tip")))));
        parts.append(&b);
    }
    d.body.append(&parts);
    let note = css(wrap_label(""), "dim small");
    note.set_width_chars(50);
    d.body.append(&note);

    let pick = |list: &'static [(&str, &str)], now: &str, name: &str| {
        let d = gtk::DropDown::from_strings(&list.iter().map(|x| tr(x.1)).collect::<Vec<_>>());
        d.set_selected(list.iter().position(|x| x.0 == now).unwrap_or(0) as u32);
        describe(&d, tr(name));
        d
    };
    let (on, how) = (pick(FOR, &o.on, "ow_for"), pick(HOW, &o.how, "ow_how"));
    let ends = entry(&o.ends, "ow_ends_tip");
    ends.set_placeholder_text(Some("jpg png webp"));
    ltr(&ends);
    let ends_field = field(&ends);
    let two = hbox(12);
    two.set_homogeneous(true);
    two.set_margin_top(6);
    for (t, x) in [("ow_for", &on), ("ow_how", &how)] {
        let v = vbox(4);
        v.append(&css(label(tr(t)), "bold"));
        v.append(x);
        two.append(&v);
    }
    d.body.append(&two);
    d.body.append(&ends_field);
    let sure = gtk::CheckButton::with_label(tr("ow_sure"));
    sure.set_active(o.ask);
    d.body.append(&sure);

    head("ow_icon");
    let icon = Rc::new(RefCell::new(o.icon.clone()));
    let row = hbox(4);
    let all: Rc<RefCell<Vec<gtk::Button>>> = Rc::default();
    for i in ICONS {
        let (icon, all2) = (icon.clone(), all.clone());
        let b = css(button(i, None, "", move || {
            icon.replace(i.to_string());
            for (b, k) in all2.borrow().iter().zip(ICONS) {
                if k == i { b.add_css_class("on") } else { b.remove_css_class("on") }
            }
        }), "seg pickicon");
        describe(&b, &i.trim_start_matches("l/").replace('-', " "));
        if o.icon == *i {
            b.add_css_class("on");
        }
        row.append(&b);
        all.borrow_mut().push(b);
    }
    d.body.append(&row);

    let (name2, run2, on2, ends2, how2) = (name.clone(), run.clone(), on.clone(), ends.clone(), how.clone());
    d.go(tr("save"), move || {
        let new = Own {
            name: name2.text().trim().into(),
            run: run2.text().trim().into(),
            icon: icon.borrow().clone(),
            on: FOR[on2.selected() as usize % FOR.len()].0.into(),
            ends: ends2.text().trim().into(),
            how: HOW[how2.selected() as usize % HOW.len()].0.into(),
            ask: sure.is_active(),
            off: o.off,
        };
        config::set(|c| match at.and_then(|i| c.own.get_mut(i)) {
            Some(x) => *x = new,
            None => c.own.push(new),
        });
        then();
    });
    let go = d.buttons.last_child();
    d.cancel();
    let check = {
        let (name, run, on, ends, ends_field) = (name.clone(), run.clone(), on.clone(), ends.clone(), ends_field.clone());
        move || {
            let k = FOR[on.selected() as usize % FOR.len()].0;
            ends_field.set_visible(k == "ends");
            let r = run.text().trim().to_string();
            let wrong = !r.is_empty() && mistake(&r);
            let bare = !r.contains("{file}") && !r.contains("{files}") && k != "here";
            note.set_text(tr(match () {
                _ if wrong => "ow_wrong",
                _ if bare && !r.is_empty() => "ow_bare",
                _ => "ow_note",
            }));
            if wrong { note.add_css_class("warn") } else { note.remove_css_class("warn") }
            if let Some(g) = &go {
                g.set_sensitive(!wrong && !r.is_empty() && !name.text().trim().is_empty() && (k != "ends" || !ends.text().trim().is_empty()));
            }
        }
    };
    check();
    for e in [&name, &run, &ends] {
        let c = check.clone();
        e.connect_changed(move |_| c());
    }
    on.connect_selected_notify(move |_| check());
    d.window.present();
    if name.text().is_empty() { name.grab_focus() } else {
        name.select_region(0, 0);
        run.grab_focus_without_selecting()
    };
}
/// Moves an action up or down the list.
pub fn shift<T>(v: &mut [T], i: usize, by: i32) {
    let to = i as i32 + by;
    if to >= 0 && (to as usize) < v.len() && i < v.len() {
        v.swap(i, to as usize);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn out(run: &str, p: &[PathBuf]) -> Vec<String> {
        let s = script(run);
        rounds(&s, p, false).iter().map(|r| String::from_utf8(command(&s, r).stdout(Stdio::piped()).output().unwrap().stdout).unwrap()).collect()
    }
    #[test]
    fn names_are_never_commands() {
        let t = tempfile::tempdir().unwrap();
        let evil = ["a b.txt", "$(touch hacked).txt", "`touch hacked`.txt", "x'; touch hacked; '.txt", "x\"; touch hacked; \".txt", "-n *.txt", "שלום עולם.txt", "l\nm.txt"];
        for n in evil {
            let p = t.path().join(n);
            std::fs::write(&p, "").unwrap();
            let full = p.to_str().unwrap();
            for run in ["printf %s {file}", "printf %s \"{file}\"", "printf %s '{file}'", "printf %s \"$(printf %s \"{file}\")\"", "printf %s \"$(printf %s {file})\"", "x={file}; printf %s \"$x\"", "(printf %s {file})", "printf %s {files}", "printf %s \"`printf %s {file}`\"", "printf %s \"`printf %s \"{file}\"`\"", "x=`printf %s {file}`; printf %s \"$x\"", "printf %s \"`printf %s '{file}'`\""] {
                assert_eq!(out(run, &[p.clone()]), [full], "{run} {n}");
            }
            assert_eq!(out("printf %s \"<{name}>\" .{ext} {folder}", &[p.clone()]), [format!("<{}>.txt{}", n.strip_suffix(".txt").unwrap(), t.path().display())]);
            let s = script("printf %s {file}");
            let mut w = written(&s, &rounds(&s, &[p.clone()], false), "end");
            w.push("");
            let o = Command::new("sh").arg("-c").arg(w).stdin(Stdio::null()).output().unwrap();
            assert_eq!(String::from_utf8(o.stdout).unwrap(), format!("{full}\nend"));
        }
        assert!(!t.path().join("hacked").exists());
        // a word that means nothing stays as it is
        assert_eq!(script("a {b} {new.} ${X} {new.a/b}").text.lines().last(), Some("a {b} {new.} ${X} {new.a/b}"));
    }
    #[test]
    fn once_or_for_each() {
        let t = tempfile::tempdir().unwrap();
        let p: Vec<PathBuf> = ["a.png", "b.png", "a.webp"].iter().map(|n| t.path().join(n)).collect();
        p.iter().for_each(|p| std::fs::write(p, "").unwrap());
        assert_eq!(out("echo $#", &p), ["3\n"]);
        assert_eq!(out("echo {name}", &p), ["a\n", "b\n", "a\n"]);
        std::fs::write(t.path().join("b.jpg"), "old").unwrap();
        // nothing that is there is written over, nor what an earlier round makes
        let s = script("cp {file} {new.jpg}");
        let new: Vec<_> = rounds(&s, &p, false).into_iter().flat_map(|r| r.new).map(|p| p.file_name().unwrap().to_str().unwrap().to_string()).collect();
        assert_eq!(new, ["a.jpg", "b (2).jpg", "a (2).jpg"]);
        assert_eq!(script("x {new.pdf} {new.txt} {new.pdf}").new, ["pdf", "txt"]);
        let here = &rounds(&script("ls {folder}"), &[t.path().into()], true)[0];
        assert_eq!((here.dir.as_path(), here.args[3].as_os_str()), (t.path(), t.path().as_os_str()));
    }
    #[test]
    fn failing_and_stopping() {
        let t = tempfile::tempdir().unwrap();
        let p = [t.path().join("a.txt")];
        let run = |c: &str, stop: &dyn Fn() -> bool| {
            let s = script(c);
            wait(&s, &rounds(&s, &p, false)[0], stop)
        };
        assert!(run("true", &|| false).is_ok());
        assert!(matches!(run("echo one >&2; echo two >&2; exit 3", &|| false), Err(Fault::Command(t)) if t == "one\ntwo"));
        assert!(matches!(run("exit 3", &|| false), Err(Fault::Command(t)) if t == "exit 3"));
        // what it started is stopped too
        let since = Instant::now();
        assert!(matches!(run("sleep 30 | sleep 30", &|| true), Err(Fault::Stopped)));
        assert!(since.elapsed() < Duration::from_secs(2));
        assert!(mistake("echo \"a") && mistake("if") && !mistake("echo {file} && ls"));
        READY.iter().for_each(|r| assert!(!mistake(r.3) && FOR.iter().any(|f| f.0 == r.1) && HOW.iter().any(|h| h.0 == r.4), "{}", r.0));
        ICONS.iter().for_each(|i| assert!(i.strip_prefix("l/").is_none_or(|n| crate::symbols::path(n).is_some()), "{i}"));
    }
    #[test]
    fn for_which_files() {
        let e = |n: &str| Entry { is_dir: !n.contains('.'), ..Entry::new(PathBuf::from("/nowhere").join(n)) };
        let f = |on: &str, ends: &str, v: &[&str]| fits(&Own { on: on.into(), ends: ends.into(), ..Default::default() }, &v.iter().map(|n| e(n)).collect::<Vec<_>>());
        assert!(f("any", "", &["a.txt", "dir"]) && !f("any", "", &[]));
        assert!(f("k_image", "", &["a.JPG", "b.png"]) && !f("k_image", "", &["a.jpg", "b.txt"]) && !f("k_image", "", &["dir"]));
        assert!(f("ends", ".jpg, *.Png", &["a.jpg", "b.png"]) && !f("ends", "jpg", &["a.gif"]) && !f("ends", "", &["a.gif"]));
        assert!(f("dirs", "", &["dir"]) && !f("files", "", &["dir"]) && !f("here", "", &["dir"]));
    }
}
