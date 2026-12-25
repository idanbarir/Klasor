//! Sheets as tables to look at: Excel, OpenDocument and CSV. Values are
//! written the way the file asks for: dates, money, percents, decimals.

use crate::doc::{att, kid};
use gtk::glib;
use roxmltree::{Document, Node};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::Path;

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Cell {
    pub text: String,
    /// Numbers, dates and money stand at the end of the cell.
    pub num: bool,
    pub bold: bool,
}
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Sheet {
    pub name: String,
    /// The first column is on the right.
    pub rtl: bool,
    /// With the number each row has in the file; hidden rows are left out.
    pub rows: Vec<(usize, Vec<Cell>)>,
    /// Hidden columns.
    pub hide: Vec<usize>,
    pub more: bool,
    /// Rows that are hidden.
    gone: HashSet<usize>,
}
impl Sheet {
    pub fn wide(&self) -> usize {
        self.rows.iter().map(|r| r.1.len()).max().unwrap_or(0)
    }
    /// Adds a row. False when there is no room for more.
    fn add(&mut self, n: usize, mut v: Vec<Cell>) -> bool {
        while v.last().is_some_and(|c| c.text.is_empty()) {
            v.pop();
        }
        if v.is_empty() {
            return true;
        }
        if self.rows.len() >= ROWS {
            self.more = true;
            return false;
        }
        if v.len() > COLS {
            v.truncate(COLS);
            self.more = true;
        }
        // a few empty rows are part of how the sheet looks; thousands are not
        let last = self.rows.last().map_or(0, |r| r.0);
        if n > last + 1 && n - last <= 20 {
            self.rows.extend((last + 1..n).filter(|i| !self.gone.contains(i)).map(|i| (i, vec![])));
        }
        self.rows.push((n, v));
        true
    }
}
const ROWS: usize = 2000;
const COLS: usize = 80;
const SHEETS: usize = 40;
const MAX_SHEET: u64 = 6 << 20;
const MAX_WORDS: u64 = 24 << 20;
const MAX_ODS: u64 = 40 << 20;

/// The sheets of a file, without the hidden ones. None if it cannot be read.
pub fn read(p: &Path, ext: &str) -> Option<Vec<Sheet>> {
    let (p, ext) = (p.to_path_buf(), ext.to_string());
    let f = move || match ext.as_str() {
        "ods" | "ots" => open(&p),
        "csv" | "tsv" => {
            let (s, more) = crate::doc::plain(&p, crate::doc::MAX_TEXT)?;
            Some(vec![plain(&s, more)])
        }
        _ => excel(&p),
    };
    // as with documents: room for deep nesting, and a panic stays in here
    std::thread::Builder::new().stack_size(64 << 20).spawn(f).ok()?.join().ok().flatten()
}
/// The beginning of a part of the file, and whether it was cut.
fn part(z: &mut zip::ZipArchive<std::fs::File>, name: &str, most: u64) -> Option<(String, bool)> {
    let mut b = vec![];
    z.by_name(name).ok()?.take(most + 1).read_to_end(&mut b).ok()?;
    let cut = b.len() as u64 > most;
    Some((String::from_utf8_lossy(&b).into_owned(), cut))
}
/// Closes what was cut in the middle after the last whole `item`.
fn mend(s: &mut String, item: &str, outer: &[&str]) {
    let end = format!("{item}>");
    let mut to = s.len();
    while let Some(i) = s[..to].rfind(&end) {
        // the prefix differs from one program to another
        let tag = s[..i].rfind("</").map(|j| s[j + 2..i].to_string());
        if let Some(p) = tag.filter(|p| p.is_empty() || p.ends_with(':') && !p.contains(['<', '>'])) {
            s.truncate(i + end.len());
            outer.iter().for_each(|o| s.push_str(&format!("</{p}{o}>")));
            return;
        }
        to = i;
    }
}

// ---- Excel ----

fn excel(p: &Path) -> Option<Vec<Sheet>> {
    let mut z = zip::ZipArchive::new(std::fs::File::open(p).ok()?).ok()?;
    let book = part(&mut z, "xl/workbook.xml", MAX_SHEET)?.0;
    let book = Document::parse(&book).ok()?;
    let rels = part(&mut z, "xl/_rels/workbook.xml.rels", MAX_SHEET)?.0;
    let rels = Document::parse(&rels).ok()?;
    let to: HashMap<&str, &str> = rels.root_element().children().filter_map(|r| Some((att(r, "Id")?, att(r, "Target")?))).collect();
    let words = words(&mut z);
    let looks = looks(&mut z);
    let root = book.root_element();
    let old_mac = kid(root, "workbookPr").and_then(|p| att(p, "date1904")).is_some_and(|v| v == "1" || v == "true");
    let mut out = vec![];
    for s in kid(root, "sheets")?.children().filter(|s| s.is_element() && !matches!(att(*s, "state"), Some("hidden" | "veryHidden"))).take(SHEETS) {
        let Some(t) = att(s, "id").and_then(|i| to.get(i)) else { continue };
        let path = t.strip_prefix('/').map_or_else(|| format!("xl/{t}"), Into::into);
        // charts on a sheet of their own have no cells
        let Some((mut x, cut)) = part(&mut z, &path, MAX_SHEET).filter(|_| path.contains("worksheet")) else { continue };
        if cut {
            mend(&mut x, "row", &["sheetData", "worksheet"]);
        }
        let Ok(d) = Document::parse(&x) else { continue };
        let mut o = Sheet { name: att(s, "name").unwrap_or_default().into(), more: cut, ..Default::default() };
        grid(&d, &mut o, &words, &looks, old_mac);
        out.push(o);
    }
    (!out.is_empty()).then_some(out)
}
/// The texts that cells point to.
fn words(z: &mut zip::ZipArchive<std::fs::File>) -> Vec<String> {
    let Some((mut s, cut)) = part(z, "xl/sharedStrings.xml", MAX_WORDS) else { return vec![] };
    if cut {
        mend(&mut s, "si", &["sst"]);
    }
    let Ok(d) = Document::parse(&s) else { return vec![] };
    d.root_element().children().filter(|n| n.is_element()).map(rich).collect()
}
/// A text in pieces, without the reading aids of Japanese.
fn rich(n: Node) -> String {
    n.descendants().filter(|t| t.tag_name().name() == "t" && !t.ancestors().any(|a| a.tag_name().name() == "rPh")).filter_map(|t| t.text()).collect()
}
/// For every cell style: how to write numbers, and whether it is bold.
fn looks(z: &mut zip::ZipArchive<std::fs::File>) -> Vec<(String, bool)> {
    let Some((s, _)) = part(z, "xl/styles.xml", MAX_SHEET) else { return vec![] };
    let Ok(d) = Document::parse(&s) else { return vec![] };
    let r = d.root_element();
    let list = |name: &str| kid(r, name).into_iter().flat_map(|n| n.children().filter(|c| c.is_element())).collect::<Vec<_>>();
    let own: HashMap<&str, &str> = list("numFmts").into_iter().filter_map(|n| Some((att(n, "numFmtId")?, att(n, "formatCode")?))).collect();
    let bold: Vec<bool> = list("fonts").into_iter().map(|f| kid(f, "b").is_some_and(|b| !matches!(att(b, "val"), Some("0" | "false")))).collect();
    list("cellXfs")
        .into_iter()
        .map(|x| {
            let id = att(x, "numFmtId").unwrap_or("0");
            let code = own.get(id).copied().unwrap_or(match id {
                "1" => "0",
                "2" => "0.00",
                "3" | "37" | "38" | "41" | "42" => "#,##0",
                "4" | "39" | "40" | "43" | "44" => "#,##0.00",
                "9" => "0%",
                "10" => "0.00%",
                "11" => "0.00E+00",
                "14" => "dd/mm/yyyy",
                "15" => "d-mmm-yy",
                "16" => "d-mmm",
                "17" => "mmm-yy",
                "18" => "h:mm AM/PM",
                "19" => "h:mm:ss AM/PM",
                "20" => "h:mm",
                "21" => "h:mm:ss",
                "22" => "dd/mm/yyyy h:mm",
                "45" => "mm:ss",
                "46" => "[h]:mm:ss",
                _ => "",
            });
            (code.into(), att(x, "fontId").and_then(|f| f.parse::<usize>().ok()).and_then(|f| bold.get(f).copied()).unwrap_or(false))
        })
        .collect()
}
fn yes(n: Node, name: &str) -> bool {
    matches!(att(n, name), Some("1" | "true"))
}
fn grid(d: &Document, o: &mut Sheet, words: &[String], looks: &[(String, bool)], old_mac: bool) {
    let r = d.root_element();
    o.rtl = r.descendants().take(60).any(|n| n.tag_name().name() == "sheetView" && yes(n, "rightToLeft"));
    let num = |n: Node, a: &str| att(n, a).and_then(|v| v.parse::<usize>().ok());
    for c in kid(r, "cols").into_iter().flat_map(|c| c.children()).filter(|c| c.is_element() && yes(*c, "hidden")) {
        if let (Some(a), Some(b)) = (num(c, "min"), num(c, "max")) {
            o.hide.extend((a.max(1)..=b.min(COLS)).map(|i| i - 1));
        }
    }
    let mut n = 0;
    for row in kid(r, "sheetData").into_iter().flat_map(|s| s.children()).filter(|n| n.is_element()) {
        n = num(row, "r").unwrap_or(n + 1);
        if yes(row, "hidden") {
            o.gone.insert(n);
            continue;
        }
        let mut v: Vec<Cell> = vec![];
        for c in row.children().filter(|n| n.is_element()) {
            let at = att(c, "r").and_then(column).unwrap_or(v.len());
            // whatever is further out only tells that there is more
            if at > COLS {
                o.more |= kid(c, "v").is_some();
                continue;
            }
            if v.len() < at {
                v.resize(at, Cell::default());
            }
            let style = att(c, "s").and_then(|s| s.parse::<usize>().ok()).and_then(|s| looks.get(s));
            let raw = kid(c, "v").and_then(|v| v.text()).unwrap_or("");
            let (text, num) = match att(c, "t").unwrap_or("n") {
                "s" => (raw.trim().parse::<usize>().ok().and_then(|i| words.get(i).cloned()).unwrap_or_else(|| "…".into()), false),
                "inlineStr" => (kid(c, "is").map(rich).unwrap_or_default(), false),
                "b" => (if raw == "1" { "TRUE" } else { "FALSE" }.into(), false),
                "str" | "e" => (raw.into(), false),
                _ => match raw.trim().parse::<f64>() {
                    Ok(x) => (write(x, style.map_or("", |s| &s.0), old_mac), true),
                    _ => (raw.into(), true),
                },
            };
            v.push(Cell { text, num, bold: style.is_some_and(|s| s.1) });
        }
        if !o.add(n, v) {
            break;
        }
    }
}
/// "AB12" is column 27, counting from 0.
fn column(r: &str) -> Option<usize> {
    let n = r.bytes().take_while(|b| b.is_ascii_alphabetic()).take(4).fold(0, |n, b| n * 26 + (b.to_ascii_uppercase() - b'A') as usize + 1);
    n.checked_sub(1)
}
/// The letters over a column.
pub fn letters(mut n: usize) -> String {
    let mut s = vec![];
    loop {
        s.push((b'A' + (n % 26) as u8) as char);
        if n < 26 {
            return s.iter().rev().collect();
        }
        n = n / 26 - 1;
    }
}

/// A number as `code`, Excel's language of formats, asks for.
fn write(v: f64, code: &str, old_mac: bool) -> String {
    let parts = sections(code);
    let (s, minus) = match parts.len() {
        0 => return general(v),
        1 => (&parts[0], v < 0.),
        // a section for negative numbers says by itself how to mark them
        _ if v < 0. => (&parts[1], false),
        n if v == 0. && n > 2 => (&parts[2], false),
        _ => (&parts[0], false),
    };
    let date = s.iter().any(|b| matches!(b, Bit::Sign(c) if "ymdhs".contains(c.to_ascii_lowercase())) || matches!(b, Bit::Long(_)));
    if date && !s.iter().any(|b| matches!(b, Bit::Sign('G'))) {
        return when(v, s, old_mac).unwrap_or_else(|| general(v));
    }
    let odd = |b: &Bit| matches!(b, Bit::Sign(c) if !"0#?.,%".contains(*c));
    if s.iter().any(odd) {
        // fractions, powers of ten, "General" with words around it
        return general(v);
    }
    let sign = |b: &Bit| matches!(b, Bit::Sign(c) if *c != '%');
    let digits: String = s.iter().filter(|b| sign(b)).map(|b| if let Bit::Sign(c) = b { *c } else { ' ' }).collect();
    let mut x = v.abs();
    if s.iter().any(|b| matches!(b, Bit::Sign('%'))) {
        x *= 100.;
    }
    let body = digits.trim_end_matches(',');
    x /= 1000f64.powi((digits.len() - body.len()) as i32);
    let (whole, dec) = body.split_once('.').unwrap_or((body, ""));
    let (most, least) = (dec.chars().filter(|c| *c != ',').count().min(15), dec.matches('0').count().min(15));
    let mut n = format!("{x:.most$}");
    while most > 0 && n.len() - n.find('.').unwrap_or(n.len()) - 1 > least && n.ends_with('0') {
        n.pop();
    }
    let n = n.trim_end_matches('.');
    let zero = !n.bytes().any(|b| (b'1'..=b'9').contains(&b));
    let (a, tail) = n.split_once('.').map_or((n, String::new()), |(a, b)| (a, format!(".{b}")));
    let a = format!("{a:0>w$}", w = whole.matches('0').count().min(20));
    let a: String = if whole.contains(',') { a.chars().enumerate().flat_map(|(i, c)| [(i > 0 && (a.len() - i) % 3 == 0).then_some(','), Some(c)]).flatten().collect() } else { a };
    let mut out = String::from(if minus && !zero { "-" } else { "" });
    let mut done = false;
    for b in s {
        match b {
            Bit::Text(t) => out.push_str(t),
            Bit::Sign('%') => out.push('%'),
            _ if !done => {
                done = true;
                out.push_str(&a);
                out.push_str(&tail);
            }
            _ => {}
        }
    }
    out.trim().into()
}
/// A piece of a number format.
#[derive(PartialEq, Debug)]
enum Bit {
    Text(String),
    /// A letter with a meaning.
    Sign(char),
    /// Hours, minutes or seconds that go on past a day.
    Long(char),
}
/// The parts of a format: for positive numbers, negative ones, and zero.
fn sections(code: &str) -> Vec<Vec<Bit>> {
    if code.is_empty() || code.eq_ignore_ascii_case("general") || code == "@" {
        return vec![];
    }
    let mut out = vec![vec![]];
    // one letter for "morning or evening", or its M would be a month
    let code = code.replace("AM/PM", "~").replace("am/pm", "~").replace("A/P", "~");
    let mut c = code.chars();
    while let Some(x) = c.next() {
        let bit = match x {
            ';' => {
                out.push(vec![]);
                continue;
            }
            '"' => Bit::Text(c.by_ref().take_while(|c| *c != '"').collect()),
            '\\' => Bit::Text(c.next().into_iter().collect()),
            // a gap as wide as the next letter
            '_' => {
                c.next();
                Bit::Text(" ".into())
            }
            // fills the cell with the next letter
            '*' => {
                c.next();
                continue;
            }
            '[' => {
                let s: String = c.by_ref().take_while(|c| *c != ']').collect();
                match s.strip_prefix('$') {
                    Some(m) => Bit::Text(m.split('-').next().unwrap_or("").into()),
                    None if !s.is_empty() && s.chars().all(|c| "hmsHMS".contains(c)) => Bit::Long(s.chars().next().unwrap().to_ascii_lowercase()),
                    // colours and conditions
                    None => continue,
                }
            }
            '0' | '#' | '?' | '.' | ',' | '%' | '/' | '@' | '~' => Bit::Sign(x),
            _ if x.is_ascii_alphabetic() => Bit::Sign(x),
            _ => Bit::Text(x.into()),
        };
        out.last_mut().unwrap().push(bit);
    }
    out
}
/// A number as it is, without the noise of its last binary digits.
fn general(v: f64) -> String {
    if v != 0. && !(1e-7..1e15).contains(&v.abs()) {
        return format!("{v:.5E}").replace("00000E", "E").replace(".E", "E");
    }
    let s = format!("{v:.9}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0" } else { s }.into()
}
/// Days since 1900 as a date, in the order the format puts it.
fn when(v: f64, s: &[Bit], old_mac: bool) -> Option<String> {
    let secs = ((v - if old_mac { 24107. } else { 25569. }) * 86400.).round();
    if !(0. ..3e6).contains(&v) {
        return None;
    }
    let d = glib::DateTime::from_unix_utc(secs as i64).ok()?;
    let all = (v * 86400.).round() as i64;
    // letters that repeat are one thing: yyyy, mm
    let mut runs: Vec<(char, usize)> = vec![];
    let mut order: Vec<Result<usize, &str>> = vec![];
    for (i, b) in s.iter().enumerate() {
        match b {
            Bit::Sign(c) => {
                let c = c.to_ascii_lowercase();
                match runs.last_mut() {
                    Some(r) if r.0 == c && i > 0 && matches!(&s[i - 1], Bit::Sign(p) if p.to_ascii_lowercase() == c) => r.1 += 1,
                    _ => {
                        runs.push((c, 1));
                        order.push(Ok(runs.len() - 1));
                    }
                }
            }
            Bit::Long(c) => {
                runs.push((c.to_ascii_uppercase(), 1));
                order.push(Ok(runs.len() - 1));
            }
            Bit::Text(t) => order.push(Err(t)),
        }
    }
    let noon = runs.iter().any(|r| r.0 == '~');
    let clock = |c: char| matches!(c, 'h' | 'H' | 's' | 'S' | 'M');
    let mut out = String::new();
    for o in order {
        let i = match o {
            Err(t) => {
                out.push_str(t);
                continue;
            }
            Ok(i) => i,
        };
        let (c, n) = runs[i];
        let pad = |x: i32| if n > 1 { format!("{x:02}") } else { x.to_string() };
        // minutes are written like months; what stands beside them tells
        let near = |r: Option<&(char, usize)>| r.is_some_and(|r| clock(r.0));
        let minute = c == 'm' && n < 3 && (i > 0 && matches!(runs[i - 1].0, 'h' | 'H') || near(runs.get(i + 1)) && matches!(runs[i + 1].0, 's'));
        let f = |p: &str| d.format(p).map(|s| s.to_string()).unwrap_or_default();
        out.push_str(&match c {
            'y' if n > 2 => d.year().to_string(),
            'y' => format!("{:02}", d.year() % 100),
            'm' if minute => pad(d.minute()),
            'm' if n > 3 => f("%B"),
            'm' if n == 3 => f("%b"),
            'm' => pad(d.month()),
            'd' if n > 3 => f("%A"),
            'd' if n == 3 => f("%a"),
            'd' => pad(d.day_of_month()),
            'h' if noon => pad((d.hour() + 11) % 12 + 1),
            'h' => pad(d.hour()),
            's' => pad(d.second()),
            'H' => (all / 3600).to_string(),
            'M' => (all / 60).to_string(),
            'S' => all.to_string(),
            '~' => if d.hour() < 12 { "AM" } else { "PM" }.into(),
            '/' => "/".into(),
            '.' if n == 1 && !matches!(runs.get(i + 1), Some(('0', _))) => ".".into(),
            ',' => ",".into(),
            // parts of a second
            _ => String::new(),
        });
    }
    Some(out.trim().into())
}

// ---- OpenDocument ----

fn open(p: &Path) -> Option<Vec<Sheet>> {
    let mut z = zip::ZipArchive::new(std::fs::File::open(p).ok()?).ok()?;
    let (mut s, cut) = part(&mut z, "content.xml", MAX_ODS)?;
    if cut {
        if let Some(i) = s.rfind("</table:table-row>") {
            s.truncate(i);
            s.push_str("</table:table-row></table:table></office:spreadsheet></office:body></office:document-content>");
        }
    }
    let d = Document::parse(&s).ok()?;
    // style name -> bold, right to left, hidden
    let mut st: HashMap<&str, (bool, bool, bool)> = HashMap::new();
    for n in d.descendants().filter(|n| n.tag_name().name() == "style") {
        let Some(name) = att(n, "name") else { continue };
        let x = st.entry(name).or_default();
        for k in n.children() {
            x.0 |= k.tag_name().name() == "text-properties" && att(k, "font-weight") == Some("bold");
            x.1 |= k.tag_name().name() == "table-properties" && att(k, "writing-mode") == Some("rl-tb");
            x.2 |= k.tag_name().name() == "table-properties" && att(k, "display") == Some("false");
        }
    }
    let style = |n: Node| att(n, "style-name").and_then(|s| st.get(s)).copied().unwrap_or_default();
    let body = d.descendants().find(|n| n.tag_name().name() == "spreadsheet")?;
    let mut out = vec![];
    for t in body.children().filter(|n| n.tag_name().name() == "table" && !style(*n).2).take(SHEETS) {
        let mut o = Sheet { name: att(t, "name").unwrap_or_default().into(), rtl: style(t).1, more: false, ..Default::default() };
        let mut n = 0;
        rows(t, &mut n, &mut 0, &mut o, &|c| style(c).0);
        out.push(o);
    }
    if cut {
        out.iter_mut().last().into_iter().for_each(|o| o.more = true);
    }
    (!out.is_empty()).then_some(out)
}
fn times(n: Node, a: &str) -> usize {
    att(n, a).and_then(|v| v.parse().ok()).unwrap_or(1).max(1)
}
fn shut(n: Node) -> bool {
    matches!(att(n, "visibility"), Some("collapse" | "filter"))
}
/// Rows may be in groups, at any depth. False once there is no more room.
fn rows(t: Node, n: &mut usize, col: &mut usize, o: &mut Sheet, bold: &dyn Fn(Node) -> bool) -> bool {
    for r in t.children() {
        match r.tag_name().name() {
            "table-column" => {
                let k = times(r, "number-columns-repeated");
                if shut(r) {
                    o.hide.extend(*col..col.saturating_add(k).min(COLS));
                }
                *col = col.saturating_add(k);
            }
            "table-row-group" | "table-header-rows" | "table-rows" | "table-column-group" | "table-header-columns" | "table-columns" => {
                if !rows(r, n, col, o, bold) {
                    return false;
                }
            }
            "table-row" => {
                let k = times(r, "number-rows-repeated");
                let v = cells(r, bold);
                if shut(r) {
                    o.gone.extend(*n + 1..=n.saturating_add(k.min(ROWS)));
                } else if v.iter().any(|c| !c.text.is_empty()) {
                    for i in 0..k {
                        if !o.add(*n + 1 + i, v.clone()) {
                            return false;
                        }
                    }
                }
                *n = n.saturating_add(k);
            }
            _ => {}
        }
    }
    true
}
fn cells(r: Node, bold: &dyn Fn(Node) -> bool) -> Vec<Cell> {
    let mut v = vec![];
    for c in r.children().filter(|c| matches!(c.tag_name().name(), "table-cell" | "covered-table-cell")) {
        // the text is there as the app showed it
        let mut text = String::new();
        for p in c.children().filter(|n| n.tag_name().name() == "p") {
            if !text.is_empty() {
                text.push('\n');
            }
            for t in p.descendants() {
                match t.tag_name().name() {
                    "s" => text.push_str(&" ".repeat(times(t, "c").min(20))),
                    "tab" | "line-break" => text.push(' '),
                    _ if t.is_text() => text.push_str(t.text().unwrap_or("")),
                    _ => {}
                }
            }
        }
        let cell = Cell { num: matches!(att(c, "value-type"), Some("float" | "percentage" | "currency" | "date" | "time")), bold: !text.is_empty() && bold(c), text };
        for _ in 0..times(c, "number-columns-repeated").min(COLS + 1) {
            if v.len() > COLS {
                return v;
            }
            v.push(cell.clone());
        }
    }
    v
}

// ---- CSV ----

fn plain(s: &str, more: bool) -> Sheet {
    let sep = separator(s);
    let mut o = Sheet { more, ..Default::default() };
    let (mut row, mut cell, mut n) = (vec![], String::new(), 1);
    let (mut quoted, mut it) = (false, s.chars().peekable());
    let done = |t: &mut String| {
        let t = std::mem::take(t);
        Cell { num: number(&t), text: t, bold: false }
    };
    while let Some(c) = it.next() {
        match c {
            '"' if quoted && it.peek() == Some(&'"') => {
                it.next();
                cell.push('"');
            }
            '"' if quoted => quoted = false,
            // in the middle of a word it is a word's own: צה"ל
            '"' if cell.trim().is_empty() => {
                cell.clear();
                quoted = true;
            }
            _ if quoted => cell.push(c),
            '\r' if it.peek() == Some(&'\n') => {}
            '\n' | '\r' => {
                row.push(done(&mut cell));
                if !o.add(n, std::mem::take(&mut row)) {
                    break;
                }
                n += 1;
            }
            _ if c == sep => row.push(done(&mut cell)),
            _ => cell.push(c),
        }
    }
    row.push(done(&mut cell));
    if !(more || o.more) {
        o.add(n, row);
    }
    let all = |f: fn(char) -> bool| o.rows.iter().take(5).flat_map(|r| &r.1).flat_map(|c| c.text.chars()).filter(|c| f(*c)).count();
    o.rtl = all(|c| matches!(c, '\u{590}'..='\u{8ff}')) > all(|c| c.is_ascii_alphabetic());
    o
}
/// What parts the columns: whatever is found equally often in the first lines.
fn separator(s: &str) -> char {
    let lines: Vec<&str> = s.lines().filter(|l| !l.trim().is_empty()).take(12).collect();
    let count = |l: &str, sep: char| {
        let mut q = false;
        l.chars().filter(|c| { q ^= *c == '"'; !q && *c == sep }).count()
    };
    [',', ';', '\t', '|']
        .into_iter()
        .max_by_key(|c| {
            let v: Vec<usize> = lines.iter().map(|l| count(l, *c)).collect();
            let first = v.first().copied().unwrap_or(0);
            (v.iter().filter(|x| first > 0 && **x == first).count(), first, *c == ',')
        })
        .unwrap_or(',')
}
fn number(s: &str) -> bool {
    let s = s.trim();
    s.len() < 24 && s.bytes().any(|b| b.is_ascii_digit()) && s.chars().all(|c| c.is_ascii_digit() || ".,-+%/:₪$€£ ".contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    fn zipped(parts: &[(&str, &str)]) -> tempfile::NamedTempFile {
        let f = tempfile::NamedTempFile::new().unwrap();
        let mut z = zip::ZipWriter::new(f.reopen().unwrap());
        for (n, b) in parts {
            z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(b.as_bytes()).unwrap();
        }
        z.finish().unwrap();
        f
    }
    fn texts(s: &Sheet) -> Vec<(usize, Vec<&str>)> {
        s.rows.iter().map(|r| (r.0, r.1.iter().map(|c| c.text.as_str()).collect())).collect()
    }
    #[test]
    fn numbers_as_the_file_asks() {
        let w = |v, c| write(v, c, false);
        for (v, code, want) in [
            (0.1 + 0.2, "", "0.3"),
            (1234567.891, "#,##0.00", "1,234,567.89"),
            (-1234.6, "#,##0", "-1,235"),
            (0.256, "0.0%", "25.6%"),
            (7., "000", "007"),
            (3.5, "0.0##", "3.5"),
            (3., "0.##", "3"),
            (999.999, "0.00", "1000.00"),
            (-50., "#,##0;(#,##0)", "(50)"),
            (0., "#,##0;-#,##0;\"-\"", "-"),
            (1200., "[$₪-40D] #,##0.00", "₪ 1,200.00"),
            (1200., "#,##0 \"ש\u{5f4}ח\"", "1,200 ש״ח"),
            (1_500_000., "0.0,,\"M\"", "1.5M"),
            (46016., "dd/mm/yyyy", "25/12/2025"),
            (46016.75, "d.m.yy hh:mm", "25.12.25 18:00"),
            (46016.75, "yyyy-mm-dd\\ h:mm AM/PM", "2025-12-25 6:00 PM"),
            (46016.0, "h:mm AM/PM", "12:00 AM"),
            (1.5, "[h]:mm:ss", "36:00:00"),
            (0.5 + 5. / 1440., "mm:ss", "05:00"),
            (0.0001, "0.00E+00", "0.0001"),
        ] {
            assert_eq!(w(v, code), want, "{v} {code}");
        }
        assert_eq!(write(0., "yyyy", true), "1904");
        assert_eq!((letters(0), letters(25), letters(26), letters(701), letters(702)), ("A".into(), "Z".into(), "AA".into(), "ZZ".into(), "AAA".into()));
        assert_eq!((column("A1"), column("AB12"), column("1")), (Some(0), Some(27), None));
    }
    const NS: &str = r#"xmlns="m" xmlns:r="r""#;
    #[test]
    fn excel_sheets() {
        let one = format!(r#"<worksheet {NS}><sheetViews><sheetView rightToLeft="1"/></sheetViews><cols><col min="3" max="3" hidden="1"/></cols><sheetData>
            <row r="1"><c r="A1" t="s" s="1"><v>0</v></c><c r="D1" t="inlineStr"><is><t>ב</t></is></c></row>
            <row r="2" hidden="1"><c r="A2"><v>5</v></c></row>
            <row r="4"><c r="B4" s="2"><v>46016</v></c><c r="C4" t="b"><v>1</v></c><c r="D4" t="str"><f>A1</f><v>x</v></c></row>
            <row r="900"><c r="A900"><v>2.5</v></c></row></sheetData></worksheet>"#);
        let f = zipped(&[
            ("xl/workbook.xml", &format!(r#"<workbook {NS}><sheets><sheet name="תקציב" sheetId="1" r:id="a"/><sheet name="h" state="hidden" r:id="b"/><sheet name="2" r:id="b"/></sheets></workbook>"#)),
            ("xl/_rels/workbook.xml.rels", r#"<R><r Id="a" Target="worksheets/s1.xml"/><r Id="b" Target="/xl/worksheets/s2.xml"/></R>"#),
            ("xl/sharedStrings.xml", &format!("<sst {NS}><si><r><t>שלום </t></r><r><t>רב</t></r><rPh><t>no</t></rPh></si></sst>")),
            ("xl/styles.xml", &format!(r#"<s {NS}><fonts><font/><font><b/></font></fonts><cellXfs><xf numFmtId="0" fontId="0"/><xf fontId="1"/><xf numFmtId="14" fontId="0"/></cellXfs></s>"#)),
            ("xl/worksheets/s1.xml", &one),
            ("xl/worksheets/s2.xml", &format!("<worksheet {NS}><sheetData/></worksheet>")),
        ]);
        let v = read(f.path(), "xlsx").unwrap();
        assert_eq!(v.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["תקציב", "2"]);
        let s = &v[0];
        assert!(s.rtl && s.hide == [2] && s.rows[0].1[0].bold && !s.more);
        assert_eq!(texts(s), [(1, vec!["שלום רב", "", "", "ב"]), (3, vec![]), (4, vec!["", "25/12/2025", "TRUE", "x"]), (900, vec!["2.5"])]);
        assert!(v[1].rows.is_empty());
        let mut cut = "<x:worksheet><x:sheetData><x:row><x:c/></x:row><x:row><x:c".to_string();
        mend(&mut cut, "row", &["sheetData", "worksheet"]);
        assert_eq!(cut, "<x:worksheet><x:sheetData><x:row><x:c/></x:row></x:sheetData></x:worksheet>");
    }
    #[test]
    fn open_document_sheets() {
        let x = r#"<office:c xmlns:office="o" xmlns:table="t" xmlns:text="x" xmlns:style="s" xmlns:fo="f"><office:a>
            <style:style style:name="ta"><style:table-properties style:writing-mode="rl-tb"/></style:style>
            <style:style style:name="b"><style:text-properties fo:font-weight="bold"/></style:style></office:a>
            <office:body><office:spreadsheet><table:table table:name="א" table:style-name="ta"><table:table-column table:number-columns-repeated="1024"/>
            <table:table-header-rows><table:table-row><table:table-cell table:style-name="b"><text:p>שם<text:s/>מלא</text:p></table:table-cell><table:table-cell table:number-columns-repeated="1023"/></table:table-row></table:table-header-rows>
            <table:table-row table:number-rows-repeated="2"><table:table-cell/><table:table-cell office:value-type="float" office:value="3"><office:annotation><text:p>note</text:p></office:annotation><text:p>3.00</text:p></table:table-cell></table:table-row>
            <table:table-row table:number-rows-repeated="1048570"><table:table-cell table:number-columns-repeated="1024"/></table:table-row>
            </table:table></office:spreadsheet></office:body></office:c>"#;
        let v = read(zipped(&[("content.xml", x)]).path(), "ods").unwrap();
        assert!(v[0].rtl && v[0].rows[0].1[0].bold && v[0].rows[1].1[1].num && !v[0].more);
        assert_eq!(texts(&v[0]), [(1, vec!["שם מלא"]), (2, vec!["", "3.00"]), (3, vec!["", "3.00"])]);
    }
    #[test]
    fn comma_and_other_separators() {
        let s = plain("name,note\r\na,\"x, \"\"y\"\"\nz\"\r\nb,12.5\n", false);
        assert_eq!(texts(&s), [(1, vec!["name", "note"]), (2, vec!["a", "x, \"y\"\nz"]), (3, vec!["b", "12.5"])]);
        assert!(!s.rtl && s.rows[2].1[1].num);
        let s = plain("שם;סכום\nצה\"ל;1,5\n", false);
        assert!(s.rtl);
        assert_eq!(texts(&s)[1], (2, vec!["צה\"ל", "1,5"]));
        assert_eq!(texts(&plain("a\tb", false)), [(1, vec!["a", "b"])]);
        let s = plain(&"1,2\n".repeat(5000), false);
        assert!(s.more && s.rows.len() == ROWS);
    }
    #[test]
    fn rubbish_is_not_a_sheet() {
        let t = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(t.path(), (0..999u32).map(|i| (i * 7919 >> 3) as u8).collect::<Vec<_>>()).unwrap();
        for x in ["xlsx", "ods", "csv"] {
            assert_eq!(read(t.path(), x), None);
        }
    }
}
