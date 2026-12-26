//! Documents as text to look at: Word, OpenDocument and plain text. Only
//! what matters for reading is kept: headings, emphasis, lists, alignment.

use roxmltree::{Document, Node};
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Look {
    pub bold: bool,
    pub italic: bool,
    pub under: bool,
    pub strike: bool,
    /// A note's number, raised.
    pub note: bool,
}
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Align {
    #[default]
    Start,
    Center,
    End,
}
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Para {
    pub runs: Vec<(String, Look)>,
    /// 1 for the largest heading, 0 for ordinary text.
    pub head: u8,
    pub align: Align,
    pub indent: u8,
}
impl Para {
    #[cfg(test)]
    fn text(&self) -> String {
        self.runs.iter().map(|r| r.0.as_str()).collect()
    }
    fn push(&mut self, s: &str, l: Look) {
        match self.runs.last_mut() {
            Some(r) if r.1 == l => r.0.push_str(s),
            _ if s.is_empty() => {}
            _ => self.runs.push((s.into(), l)),
        }
    }
}
/// Enough for a long book; the rest waits for the real app.
const MAX_PARAS: usize = 6000;
const MAX_XML: u64 = 60 << 20;

/// The text, and whether there is more than is shown. None if it cannot be read.
pub fn read(p: &Path, ext: &str) -> Option<(Vec<Para>, bool)> {
    let p = p.to_path_buf();
    let ext = ext.to_string();
    let f = move || match ext.as_str() {
        "docx" | "docm" | "dotx" => word(&p),
        _ => open(&p),
    };
    // deep nesting in a hostile file needs stack; a panic must stay in here
    std::thread::Builder::new().stack_size(64 << 20).spawn(f).ok()?.join().ok().flatten()
}
fn part(z: &mut zip::ZipArchive<std::fs::File>, name: &str) -> Option<String> {
    let mut s = String::new();
    z.by_name(name).ok()?.take(MAX_XML).read_to_string(&mut s).ok()?;
    Some(s)
}
pub fn kid<'a>(n: Node<'a, 'a>, name: &str) -> Option<Node<'a, 'a>> {
    n.children().find(|c| c.tag_name().name() == name)
}
/// An attribute by its local name, whatever its prefix.
pub fn att<'a>(n: Node<'a, 'a>, name: &str) -> Option<&'a str> {
    n.attributes().find(|a| a.name() == name).map(|a| a.value())
}

// ---- Word ----

#[derive(Default)]
struct Styles {
    /// Heading level, look and list of each paragraph style.
    all: HashMap<String, (u8, Look, Option<(String, u8)>, Option<Align>)>,
    /// How each level of each list is counted.
    lists: HashMap<(String, u8), String>,
}
fn on(n: Node, name: &str) -> Option<bool> {
    kid(n, name).map(|b| !matches!(att(b, "val"), Some("0" | "false" | "none" | "off")))
}
fn look(r: Option<Node>, base: Look) -> Look {
    let Some(r) = r else { return base };
    Look {
        // right-to-left text has switches of its own
        bold: on(r, "b").or(on(r, "bCs")).unwrap_or(base.bold),
        italic: on(r, "i").or(on(r, "iCs")).unwrap_or(base.italic),
        under: on(r, "u").unwrap_or(base.under),
        strike: on(r, "strike").unwrap_or(base.strike),
        note: base.note,
    }
}
fn align(p: Node) -> Option<Align> {
    // Word's "left" is the side where the paragraph starts, also in Hebrew
    Some(match att(kid(p, "jc")?, "val")? {
        "center" => Align::Center,
        "right" | "end" => Align::End,
        _ => Align::Start,
    })
}
fn list(p: Node) -> Option<(String, u8)> {
    let n = kid(p, "numPr")?;
    let id = att(kid(n, "numId")?, "val")?;
    Some((id.into(), kid(n, "ilvl").and_then(|l| att(l, "val")).and_then(|l| l.parse().ok()).unwrap_or(0)))
}
fn styles(z: &mut zip::ZipArchive<std::fs::File>) -> Styles {
    let mut s = Styles::default();
    if let Some(x) = part(z, "word/styles.xml") {
        if let Ok(d) = Document::parse(&x) {
            let raw: Vec<_> = d.root_element().children().filter(|n| n.tag_name().name() == "style").collect();
            let by: HashMap<&str, Node> = raw.iter().filter_map(|n| Some((att(*n, "styleId")?, *n))).collect();
            for (id, n) in &by {
                // a style builds on another one
                let mut chain = vec![*n];
                while let Some(b) = kid(*chain.last().unwrap(), "basedOn").and_then(|b| att(b, "val")).and_then(|b| by.get(b)) {
                    if chain.len() > 20 {
                        break;
                    }
                    chain.push(*b);
                }
                let (mut level, mut l, mut li, mut al) = (0, Look::default(), None, None);
                for n in chain.iter().rev() {
                    let name = kid(*n, "name").and_then(|x| att(x, "val")).unwrap_or("").to_lowercase();
                    if let Some(k) = name.strip_prefix("heading ").and_then(|k| k.parse::<u8>().ok()) {
                        level = k.clamp(1, 6);
                    } else if name == "title" {
                        level = 1;
                    }
                    l = look(kid(*n, "rPr"), l);
                    if let Some(p) = kid(*n, "pPr") {
                        li = list(p).or(li);
                        al = align(p).or(al);
                    }
                }
                s.all.insert(id.to_string(), (level, l, li, al));
            }
        }
    }
    if let Some(x) = part(z, "word/numbering.xml") {
        if let Ok(d) = Document::parse(&x) {
            let kinds: HashMap<&str, Node> = d.root_element().children().filter(|n| n.tag_name().name() == "abstractNum").filter_map(|n| Some((att(n, "abstractNumId")?, n))).collect();
            for n in d.root_element().children().filter(|n| n.tag_name().name() == "num") {
                let (Some(id), Some(a)) = (att(n, "numId"), kid(n, "abstractNumId").and_then(|a| att(a, "val")).and_then(|a| kinds.get(a))) else { continue };
                for l in a.children().filter(|l| l.tag_name().name() == "lvl") {
                    if let (Some(k), Some(f)) = (att(l, "ilvl").and_then(|k| k.parse().ok()), kid(l, "numFmt").and_then(|f| att(f, "val"))) {
                        s.lists.insert((id.into(), k), f.into());
                    }
                }
            }
        }
    }
    s
}
/// Hebrew numerals as in lists: א, ב, … יא, … טו, טז.
fn hebrew(mut n: u32) -> String {
    let mut s = String::new();
    for (v, c) in [(400, 'ת'), (300, 'ש'), (200, 'ר'), (100, 'ק')] {
        while n >= v {
            s.push(c);
            n -= v;
        }
    }
    if n == 15 || n == 16 {
        s.push('ט');
        n -= 9;
    }
    for (v, c) in [(90, 'צ'), (80, 'פ'), (70, 'ע'), (60, 'ס'), (50, 'נ'), (40, 'מ'), (30, 'ל'), (20, 'כ'), (10, 'י'), (9, 'ט'), (8, 'ח'), (7, 'ז'), (6, 'ו'), (5, 'ה'), (4, 'ד'), (3, 'ג'), (2, 'ב'), (1, 'א')] {
        if n >= v {
            s.push(c);
            n -= v;
        }
    }
    s
}
fn mark(kind: &str, n: u32) -> String {
    let letter = |a: u8| ((a + ((n - 1) % 26) as u8) as char).to_string();
    match kind {
        "bullet" => "•".into(),
        "none" => String::new(),
        "hebrew1" | "hebrew2" => format!("{}.", hebrew(n)),
        "lowerLetter" => format!("{}.", letter(b'a')),
        "upperLetter" => format!("{}.", letter(b'A')),
        _ => format!("{n}."),
    }
}
struct Reader {
    s: Styles,
    out: Vec<Para>,
    count: HashMap<(String, u8), u32>,
    /// Foot- and endnotes in the order they are met: which file, which number.
    notes: Vec<(&'static str, String)>,
    more: bool,
}
fn word(p: &Path) -> Option<(Vec<Para>, bool)> {
    let mut z = zip::ZipArchive::new(std::fs::File::open(p).ok()?).ok()?;
    let x = part(&mut z, "word/document.xml")?;
    let d = Document::parse(&x).ok()?;
    let mut r = Reader { s: styles(&mut z), out: vec![], count: HashMap::new(), notes: vec![], more: false };
    r.blocks(kid(d.root_element(), "body")?);
    // the notes stand together after the text
    let met = std::mem::take(&mut r.notes);
    for part_ in ["footnote", "endnote"] {
        let Some(x) = met.iter().any(|n| n.0 == part_).then(|| part(&mut z, &format!("word/{part_}s.xml"))).flatten() else { continue };
        let Ok(d) = Document::parse(&x) else { continue };
        let by: HashMap<&str, Node> = d.root_element().children().filter_map(|n| Some((att(n, "id")?, n))).collect();
        for (i, n) in met.iter().enumerate().filter(|n| n.1.0 == part_) {
            let Some(n) = by.get(n.1.as_str()) else { continue };
            let from = r.out.len();
            r.blocks(*n);
            if let Some(p) = r.out.get_mut(from) {
                p.runs.insert(0, (format!("{} ", i + 1), Look { note: true, ..Look::default() }));
            }
        }
    }
    Some((r.out, r.more))
}
impl Reader {
    fn blocks(&mut self, n: Node) {
        for c in n.children() {
            if self.out.len() >= MAX_PARAS {
                self.more = true;
                return;
            }
            match c.tag_name().name() {
                "p" => self.para(c),
                "tbl" => {
                    for row in c.children().filter(|r| r.tag_name().name() == "tr") {
                        self.row(row);
                    }
                }
                // containers around ordinary paragraphs
                "sdt" | "sdtContent" | "ins" | "smartTag" | "customXml" => self.blocks(c),
                _ => {}
            }
        }
    }
    /// A table row in one line, its cells apart.
    fn row(&mut self, row: Node) {
        let mut line = Para::default();
        for (i, cell) in row.children().filter(|c| c.tag_name().name() == "tc").enumerate() {
            if i > 0 {
                line.push("  |  ", Look::default());
            }
            let from = self.out.len();
            self.blocks(cell);
            for (k, p) in self.out.split_off(from).into_iter().enumerate() {
                if k > 0 {
                    line.push(" ", Look::default());
                }
                p.runs.iter().for_each(|(s, l)| line.push(s, *l));
            }
        }
        self.out.push(line);
    }
    fn para(&mut self, p: Node) {
        let pr = kid(p, "pPr");
        let st = pr.and_then(|x| kid(x, "pStyle")).and_then(|s| att(s, "val")).and_then(|s| self.s.all.get(s)).map(|s| (s.0, s.1, s.2.clone(), s.3));
        let (head, base, from_style, al) = st.unwrap_or_default();
        let mut o = Para { head, align: pr.and_then(align).or(al).unwrap_or_default(), ..Para::default() };
        if let Some((id, lvl)) = pr.and_then(list).or(from_style).filter(|l| l.0 != "0") {
            let kind = self.s.lists.get(&(id.clone(), lvl)).cloned().unwrap_or("bullet".into());
            // a new item starts the deeper levels over
            self.count.retain(|k, _| k.0 != id || k.1 <= lvl);
            let n = self.count.entry((id, lvl)).or_insert(0);
            *n += 1;
            let m = mark(&kind, *n);
            if !m.is_empty() {
                o.push(&format!("{m} "), base);
            }
            o.indent = lvl + 1;
        }
        self.runs(p, base, &mut o);
        self.out.push(o);
    }
    fn runs(&mut self, n: Node, base: Look, o: &mut Para) {
        for c in n.children() {
            match c.tag_name().name() {
                "r" => {
                    let l = look(kid(c, "rPr"), base);
                    self.runs(c, l, o);
                }
                "t" => o.push(c.text().unwrap_or(""), base),
                "tab" if n.tag_name().name() == "r" => o.push("\t", base),
                "br" | "cr" => o.push("\u{2028}", base),
                "noBreakHyphen" => o.push("-", base),
                k @ ("footnoteReference" | "endnoteReference") => {
                    self.notes.push((if k == "footnoteReference" { "footnote" } else { "endnote" }, att(c, "id").unwrap_or("").into()));
                    o.push(&self.notes.len().to_string(), Look { note: true, ..base });
                }
                // what was deleted under tracked changes, and settings
                "del" | "moveFrom" | "pPr" | "rPr" | "instrText" | "Fallback" | "footnoteRef" | "endnoteRef" => {}
                "txbxContent" => {}
                _ => self.runs(c, base, o),
            }
        }
    }
}

// ---- OpenDocument ----

fn open(p: &Path) -> Option<(Vec<Para>, bool)> {
    let mut z = zip::ZipArchive::new(std::fs::File::open(p).ok()?).ok()?;
    let x = part(&mut z, "content.xml")?;
    let d = Document::parse(&x).ok()?;
    let mut st: HashMap<&str, (Look, Align)> = HashMap::new();
    for s in d.descendants().filter(|n| n.tag_name().name() == "style") {
        let t = kid(s, "text-properties");
        let get = |k: &str| t.and_then(|t| att(t, k)).unwrap_or("");
        let l = Look {
            bold: get("font-weight") == "bold" || get("font-weight-complex") == "bold",
            italic: get("font-style") == "italic" || get("font-style-complex") == "italic",
            under: !matches!(get("text-underline-style"), "" | "none"),
            strike: !matches!(get("text-line-through-style"), "" | "none"),
            note: false,
        };
        let rtl = kid(s, "paragraph-properties").and_then(|p| att(p, "writing-mode")).is_some_and(|m| m.starts_with("rl"));
        let a = match kid(s, "paragraph-properties").and_then(|p| att(p, "text-align")) {
            Some("center") => Align::Center,
            // here "right" is the side itself, unlike in Word
            Some("end") => Align::End,
            Some("right") if !rtl => Align::End,
            Some("left") if rtl => Align::End,
            _ => Align::Start,
        };
        if let Some(n) = att(s, "name") {
            st.insert(n, (l, a));
        }
    }
    let body = d.descendants().find(|n| n.tag_name().name() == "text" && n.parent().is_some_and(|p| p.tag_name().name() == "body"))?;
    let (mut out, mut notes) = (vec![], Notes::default());
    let more = !odt(body, 0, &st, &mut out, &mut notes);
    out.append(&mut notes.text);
    Some((out, more))
}
/// Notes are gathered, to stand after the text.
#[derive(Default)]
struct Notes {
    n: u32,
    text: Vec<Para>,
}
fn odt(n: Node, depth: u8, st: &HashMap<&str, (Look, Align)>, out: &mut Vec<Para>, notes: &mut Notes) -> bool {
    for c in n.children() {
        if out.len() >= MAX_PARAS {
            return false;
        }
        match c.tag_name().name() {
            k @ ("p" | "h") => {
                let (l, a) = att(c, "style-name").and_then(|s| st.get(s)).copied().unwrap_or_default();
                let head = if k == "h" { att(c, "outline-level").and_then(|l| l.parse::<u8>().ok()).unwrap_or(1).clamp(1, 6) } else { 0 };
                let mut o = Para { head, align: a, indent: depth, ..Para::default() };
                if depth > 0 && n.tag_name().name() == "list-item" && c.prev_sibling_element().is_none() {
                    o.push("• ", l);
                }
                odt_runs(c, l, st, &mut o, notes);
                out.push(o);
            }
            "list" => {
                if !odt(c, depth.saturating_add(1), st, out, notes) {
                    return false;
                }
            }
            "table-row" => {
                let mut line = Para::default();
                for (i, cell) in c.children().filter(|c| c.tag_name().name() == "table-cell").enumerate() {
                    if i > 0 {
                        line.push("  |  ", Look::default());
                    }
                    let mut v = vec![];
                    odt(cell, 0, st, &mut v, notes);
                    v.iter().flat_map(|p| &p.runs).for_each(|(s, l)| line.push(s, *l));
                }
                out.push(line);
            }
            "tracked-changes" | "sequence-decls" => {}
            _ if c.is_element() => {
                if !odt(c, depth, st, out, notes) {
                    return false;
                }
            }
            _ => {}
        }
    }
    true
}
fn odt_runs(n: Node, base: Look, st: &HashMap<&str, (Look, Align)>, o: &mut Para, notes: &mut Notes) {
    for c in n.children() {
        if c.is_text() {
            // line breaks in the file itself mean nothing here
            o.push(&c.text().unwrap_or("").replace(['\n', '\r'], " "), base);
            continue;
        }
        match c.tag_name().name() {
            "s" => o.push(&" ".repeat(att(c, "c").and_then(|n| n.parse().ok()).unwrap_or(1usize).min(200)), base),
            "tab" => o.push("\t", base),
            "line-break" => o.push("\u{2028}", base),
            "note" => {
                notes.n += 1;
                let l = Look { note: true, ..base };
                o.push(&notes.n.to_string(), l);
                let mut v = vec![Para { runs: vec![(format!("{} ", notes.n), l)], ..Para::default() }];
                if let Some(b) = kid(c, "note-body") {
                    let mut inner = vec![];
                    odt(b, 0, st, &mut inner, notes);
                    let mut it = inner.into_iter();
                    if let Some(p) = it.next() {
                        v[0].runs.extend(p.runs);
                    }
                    v.extend(it);
                }
                notes.text.append(&mut v);
            }
            "annotation" | "frame" => {}
            "span" => {
                let l = att(c, "style-name").and_then(|s| st.get(s)).map(|s| s.0).unwrap_or_default();
                odt_runs(c, Look { bold: l.bold || base.bold, italic: l.italic || base.italic, under: l.under || base.under, strike: l.strike || base.strike, note: base.note }, st, o, notes);
            }
            _ => odt_runs(c, base, st, o, notes),
        }
    }
}

// ---- plain text ----

pub const MAX_TEXT: u64 = 2 << 20;
/// The beginning of a text file, and whether there is more. None if it is
/// not text at all.
pub fn plain(p: &Path, most: u64) -> Option<(String, bool)> {
    let f = std::fs::File::open(p).ok()?;
    let more = f.metadata().ok()?.len() > most;
    let mut b = vec![];
    f.take(most).read_to_end(&mut b).ok()?;
    Some((decode(b, more)?, more))
}
fn decode(b: Vec<u8>, cut: bool) -> Option<String> {
    let wide = |f: fn([u8; 2]) -> u16| String::from_utf16_lossy(&b[2..].as_chunks().0.iter().map(|c| f(*c)).collect::<Vec<_>>());
    match b.get(..2) {
        Some([0xff, 0xfe]) => return Some(wide(u16::from_le_bytes)),
        Some([0xfe, 0xff]) => return Some(wide(u16::from_be_bytes)),
        _ => {}
    }
    if b.contains(&0) {
        return None;
    }
    let s = match std::str::from_utf8(&b) {
        Ok(s) => s.into(),
        // only the last letter was cut in half
        Err(e) if cut && b.len() - e.valid_up_to() < 4 => String::from_utf8_lossy(&b[..e.valid_up_to()]).into_owned(),
        Err(_) => {
            // an old file: Hebrew Windows if its letters come in Hebrew words, else Western.
            // letter after letter; in Western words an accent stands beside plain letters
            let he = |c: u8| (0xe0..=0xfa).contains(&c);
            let whole = b.windows(2).filter(|w| he(w[0]) && he(w[1])).count();
            let mixed = b.windows(2).filter(|w| he(w[0]) && w[1].is_ascii_alphabetic() || w[0].is_ascii_alphabetic() && he(w[1])).count();
            let odd = b.iter().filter(|c| **c < 32 && !matches!(**c, 9 | 10 | 12 | 13 | 27)).count();
            if odd > b.len() / 50 {
                return None;
            }
            let from = if whole > mixed { "WINDOWS-1255" } else { "WINDOWS-1252" };
            gtk::glib::convert_with_fallback(&b, "UTF-8", from, Some("?")).ok().map(|x| String::from_utf8_lossy(&x.0).into_owned())?
        }
    };
    Some(s.strip_prefix('\u{feff}').map(Into::into).unwrap_or(s))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::io::Write;
    pub fn zipped(parts: &[(&str, &str)]) -> tempfile::NamedTempFile {
        let f = tempfile::NamedTempFile::new().unwrap();
        let mut z = zip::ZipWriter::new(f.reopen().unwrap());
        for (n, b) in parts {
            z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(b.as_bytes()).unwrap();
        }
        z.finish().unwrap();
        f
    }
    const W: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;
    #[test]
    fn word_documents() {
        let f = zipped(&[
            ("word/styles.xml", &format!(r#"<w:styles {W}><w:style w:styleId="a1"><w:name w:val="heading 2"/><w:rPr><w:b/></w:rPr></w:style><w:style w:styleId="mine"><w:name w:val="Mine"/><w:basedOn w:val="a1"/><w:pPr><w:jc w:val="center"/></w:pPr></w:style></w:styles>"#)),
            ("word/numbering.xml", &format!(r#"<w:numbering {W}><w:abstractNum w:abstractNumId="7"><w:lvl w:ilvl="0"><w:numFmt w:val="hebrew1"/></w:lvl><w:lvl w:ilvl="1"><w:numFmt w:val="decimal"/></w:lvl></w:abstractNum><w:num w:numId="3"><w:abstractNumId w:val="7"/></w:num></w:numbering>"#)),
            ("word/footnotes.xml", &format!(r#"<w:footnotes {W}><w:footnote w:id="2"><w:p><w:r><w:footnoteRef/><w:t>the note</w:t></w:r></w:p></w:footnote></w:footnotes>"#)),
            ("word/document.xml", &format!(r#"<w:document {W}><w:body>
<w:p><w:pPr><w:pStyle w:val="mine"/><w:bidi/></w:pPr><w:r><w:t>כותרת</w:t></w:r></w:p>
<w:p><w:r><w:t xml:space="preserve">a </w:t></w:r><w:r><w:rPr><w:bCs/><w:i w:val="0"/></w:rPr><w:t>b</w:t></w:r><w:del><w:r><w:delText>gone</w:delText></w:r></w:del><w:ins><w:r><w:t>new</w:t></w:r></w:ins><w:r><w:footnoteReference w:id="2"/></w:r></w:p>
<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="3"/></w:numPr></w:pPr><w:r><w:t>x</w:t></w:r></w:p>
<w:p><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="3"/></w:numPr></w:pPr><w:r><w:t>y</w:t></w:r></w:p>
<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="3"/></w:numPr><w:jc w:val="right"/></w:pPr><w:r><w:t>z</w:t><w:tab/><w:br/></w:r></w:p>
<w:tbl><w:tr><w:tc><w:p><w:r><w:t>1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>2</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
</w:body></w:document>"#)),
        ]);
        let (v, more) = read(f.path(), "docx").unwrap();
        assert!(!more);
        assert_eq!(v.iter().map(|p| p.text()).collect::<Vec<_>>(), ["כותרת", "a bnew1", "א. x", "1. y", "ב. z\t\u{2028}", "1  |  2", "1 the note"]);
        assert_eq!((v[0].head, v[0].align, v[0].runs[0].1.bold), (2, Align::Center, true));
        assert_eq!(v[1].runs.iter().map(|r| (r.0.as_str(), r.1.bold, r.1.note)).collect::<Vec<_>>(), [("a ", false, false), ("b", true, false), ("new", false, false), ("1", false, true)]);
        assert_eq!((v[3].indent, v[4].align), (2, Align::End));
        assert_eq!([1, 11, 15, 16, 27, 115].map(hebrew), ["א", "יא", "טו", "טז", "כז", "קטו"]);
    }
    #[test]
    fn open_documents() {
        let f = zipped(&[("content.xml", r#"<o xmlns:office="o" xmlns:text="t" xmlns:style="s" xmlns:fo="f"><style:style style:name="B"><style:text-properties fo:font-weight="bold"/></style:style><office:body><office:text><text:h text:outline-level="1">H</text:h><text:p>a<text:s text:c="2"/><text:span text:style-name="B">b</text:span><text:note><text:note-body><text:p>no</text:p></text:note-body></text:note></text:p><text:list><text:list-item><text:p>i</text:p></text:list-item></text:list></office:text></office:body></o>"#)]);
        let (v, _) = read(f.path(), "odt").unwrap();
        assert_eq!(v.iter().map(|p| p.text()).collect::<Vec<_>>(), ["H", "a  b1", "• i", "1 no"]);
        assert_eq!((v[0].head, v[1].runs[1].1.bold, v[2].indent), (1, true, 1));
    }
    #[test]
    fn hostile_documents() {
        let deep = format!("<w:document {W}><w:body>{}{}</w:body></w:document>", "<w:sdt>".repeat(100_000), "</w:sdt>".repeat(100_000));
        read(zipped(&[("word/document.xml", &deep)]).path(), "docx");
        let bomb = r#"<!DOCTYPE x [<!ENTITY a "aaaaaaaaaa"><!ENTITY b "&a;&a;&a;&a;">]><x>&b;</x>"#;
        assert!(read(zipped(&[("word/document.xml", bomb)]).path(), "docx").is_none());
        assert!(read(Path::new("/nowhere"), "docx").is_none());
    }
    #[test]
    fn old_and_new_text() {
        let d = |b: &[u8]| decode(b.to_vec(), false);
        assert_eq!(d("שלום".as_bytes()).as_deref(), Some("שלום"));
        assert_eq!(d(b"\xf9\xec\xe5\xed \xf2\xe5\xec\xed").as_deref(), Some("שלום עולם"));
        assert_eq!(d(b"trait\xe9 d\xe9j\xe0 vu").as_deref(), Some("traité déjà vu"));
        assert_eq!(d(b"\xff\xfeh\0i\0").as_deref(), Some("hi"));
        assert_eq!(d(b"a\0b"), None);
        assert_eq!(decode("אב".as_bytes()[..3].to_vec(), true).as_deref(), Some("א"));
    }
}
