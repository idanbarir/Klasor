//! Empty documents for "New file". Built from their parts, so that they start
//! in the direction and language of the interface.

use crate::i18n::rtl;
use std::io::{Cursor, Write};
use zip::write::SimpleFileOptions;

/// Name of the text for its row, the ending, and the icon in the menu.
pub const KINDS: &[(&str, &str, &str)] = &[("bl_text", "txt", "l/file-text"), ("bl_doc", "docx", "documents"), ("bl_sheet", "xlsx", "l/table"), ("bl_slides", "pptx", "l/presentation"), ("bl_md", "md", "l/hash")];

pub fn make(ext: &str) -> Vec<u8> {
    let r = rtl();
    match ext {
        "docx" => pack(&doc(r)),
        "xlsx" => pack(&sheet(r)),
        "pptx" => pack(&slides(r)),
        _ => vec![],
    }
}

type Parts = Vec<(&'static str, String)>;
fn pack(parts: &Parts) -> Vec<u8> {
    let mut z = zip::ZipWriter::new(Cursor::new(vec![]));
    for (name, text) in parts {
        // in memory this has nothing to fail on
        z.start_file(*name, SimpleFileOptions::default()).unwrap();
        write!(z, "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n{text}").unwrap();
    }
    z.finish().unwrap().into_inner()
}
const OFFICE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
fn types(parts: &[(&str, &str)]) -> String {
    let all: String = parts.iter().map(|(p, t)| format!(r#"<Override PartName="/{p}" ContentType="application/vnd.openxmlformats-officedocument.{t}+xml"/>"#)).collect();
    format!(r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/>{all}</Types>"#)
}
/// Links to other parts, numbered from rId1.
fn rels(to: &[(&str, &str)]) -> String {
    let all: String = to.iter().enumerate().map(|(i, (t, p))| format!(r#"<Relationship Id="rId{}" Type="{OFFICE}/{t}" Target="{p}"/>"#, i + 1)).collect();
    format!(r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{all}</Relationships>"#)
}

fn doc(r: bool) -> Parts {
    const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    let (bidi, run) = if r { ("<w:bidi/>", "<w:rtl/>") } else { ("", "") };
    let heads: String = [(1, 32), (2, 28), (3, 24)].map(|(n, size)| format!(r#"<w:style w:type="paragraph" w:styleId="Heading{n}"><w:name w:val="heading {n}"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:uiPriority w:val="9"/><w:qFormat/><w:pPr><w:keepNext/><w:spacing w:before="240" w:after="80"/><w:outlineLvl w:val="{}"/></w:pPr><w:rPr><w:b/><w:bCs/><w:sz w:val="{size}"/><w:szCs w:val="{size}"/></w:rPr></w:style>"#, n - 1)).concat();
    vec![
        ("[Content_Types].xml", types(&[("word/document.xml", "wordprocessingml.document.main"), ("word/styles.xml", "wordprocessingml.styles")])),
        ("_rels/.rels", rels(&[("officeDocument", "word/document.xml")])),
        ("word/_rels/document.xml.rels", rels(&[("styles", "styles.xml")])),
        ("word/document.xml", format!(r#"<w:document xmlns:w="{W}"><w:body><w:p/><w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="708" w:footer="708" w:gutter="0"/>{bidi}</w:sectPr></w:body></w:document>"#)),
        ("word/styles.xml", format!(r#"<w:styles xmlns:w="{W}"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Arial" w:eastAsia="Arial" w:hAnsi="Arial" w:cs="Arial"/><w:sz w:val="22"/><w:szCs w:val="22"/><w:lang w:val="en-US" w:eastAsia="en-US" w:bidi="he-IL"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="120" w:line="276" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:qFormat/><w:pPr>{bidi}</w:pPr><w:rPr>{run}</w:rPr></w:style>{heads}</w:styles>"#)),
    ]
}

fn sheet(r: bool) -> Parts {
    const X: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    let (name, side) = if r { ("גיליון1", r#" rightToLeft="1""#) } else { ("Sheet1", "") };
    vec![
        ("[Content_Types].xml", types(&[("xl/workbook.xml", "spreadsheetml.sheet.main"), ("xl/worksheets/sheet1.xml", "spreadsheetml.worksheet"), ("xl/styles.xml", "spreadsheetml.styles")])),
        ("_rels/.rels", rels(&[("officeDocument", "xl/workbook.xml")])),
        ("xl/_rels/workbook.xml.rels", rels(&[("worksheet", "worksheets/sheet1.xml"), ("styles", "styles.xml")])),
        ("xl/workbook.xml", format!(r#"<workbook xmlns="{X}" xmlns:r="{OFFICE}"><sheets><sheet name="{name}" sheetId="1" r:id="rId1"/></sheets></workbook>"#)),
        ("xl/worksheets/sheet1.xml", format!(r#"<worksheet xmlns="{X}"><sheetViews><sheetView{side} tabSelected="1" workbookViewId="0"/></sheetViews><sheetData/></worksheet>"#)),
        ("xl/styles.xml", format!(r#"<styleSheet xmlns="{X}"><fonts count="1"><font><sz val="11"/><name val="Arial"/><family val="2"/></font></fonts><fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills><borders count="1"><border><left/><right/><top/><bottom/><diagonal/></border></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs><cellXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/></cellXfs><cellStyles count="1"><cellStyle name="Normal" xfId="0" builtinId="0"/></cellStyles></styleSheet>"#)),
    ]
}

/// One title slide, and beside it a layout with a title and text.
fn slides(r: bool) -> Parts {
    const NS: &str = r#"xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main""#;
    const TOP: &str = r#"<p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/><a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr>"#;
    let (algn, flag, lang) = if r { ("r", "1", "he-IL") } else { ("l", "0", "en-US") };
    // `at` is x, y, width, height; none: as in the layout
    let shape = |id: u32, name: &str, ph: &str, at: Option<[u32; 4]>, body: &str| {
        let at = at.map_or(String::new(), |[x, y, w, h]| format!(r#"<a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{w}" cy="{h}"/></a:xfrm>"#));
        format!(r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="{name}"/><p:cNvSpPr><a:spLocks noGrp="1"/></p:cNvSpPr><p:nvPr><p:ph {ph}/></p:nvPr></p:nvSpPr><p:spPr>{at}</p:spPr><p:txBody>{body}<a:p><a:endParaRPr lang="{lang}"/></a:p></p:txBody></p:sp>"#)
    };
    let plain = "<a:bodyPr/><a:lstStyle/>";
    let centre = |anchor: &str, size: u32| format!(r#"<a:bodyPr anchor="{anchor}"/><a:lstStyle><a:lvl1pPr marL="0" indent="0" algn="ctr" rtl="{flag}"><a:buNone/><a:defRPr sz="{size}"/></a:lvl1pPr></a:lstStyle>"#);
    let (title, body) = ([838200, 365125, 10515600, 1325563], [838200, 1825625, 10515600, 4351338]);
    let layout = |kind: &str, name: &str, s: String| format!(r#"<p:sldLayout {NS} type="{kind}" preserve="1"><p:cSld name="{name}"><p:spTree>{TOP}{s}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>"#);
    let level = |n: u32, size: u32| format!(r#"<a:lvl{n}pPr marL="{m}" marR="{m}" indent="-228600" algn="{algn}" defTabSz="914400" rtl="{flag}"><a:lnSpc><a:spcPct val="100000"/></a:lnSpc><a:spcBef><a:spcPts val="800"/></a:spcBef><a:buFont typeface="Arial"/><a:buChar char="•"/><a:defRPr sz="{size}"><a:solidFill><a:schemeClr val="tx1"/></a:solidFill><a:latin typeface="+mn-lt"/><a:cs typeface="+mn-cs"/></a:defRPr></a:lvl{n}pPr>"#, m = 228600 + (n - 1) * 457200);
    let levels: String = [(1, 2800), (2, 2400), (3, 2000), (4, 1800), (5, 1800)].map(|(n, s)| level(n, s)).concat();
    let colour = |n: &str, c: &str| format!(r#"<a:{n}><a:srgbClr val="{c}"/></a:{n}>"#);
    let colours: String = [("dk1", "000000"), ("lt1", "FFFFFF"), ("dk2", "44546A"), ("lt2", "E7E6E6"), ("accent1", "4472C4"), ("accent2", "ED7D31"), ("accent3", "A5A5A5"), ("accent4", "FFC000"), ("accent5", "5B9BD5"), ("accent6", "70AD47"), ("hlink", "0563C1"), ("folHlink", "954F72")].map(|(n, c)| colour(n, c)).concat();
    let font = r#"<a:latin typeface="Arial"/><a:ea typeface=""/><a:cs typeface="Arial"/>"#;
    let fill = r#"<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>"#;
    let line = |w: u32| format!(r#"<a:ln w="{w}">{fill}</a:ln>"#);
    let none = "<a:effectStyle><a:effectLst/></a:effectStyle>";
    vec![
        ("[Content_Types].xml", types(&[("ppt/presentation.xml", "presentationml.presentation.main"), ("ppt/slides/slide1.xml", "presentationml.slide"), ("ppt/slideMasters/slideMaster1.xml", "presentationml.slideMaster"), ("ppt/slideLayouts/slideLayout1.xml", "presentationml.slideLayout"), ("ppt/slideLayouts/slideLayout2.xml", "presentationml.slideLayout"), ("ppt/theme/theme1.xml", "theme")])),
        ("_rels/.rels", rels(&[("officeDocument", "ppt/presentation.xml")])),
        ("ppt/_rels/presentation.xml.rels", rels(&[("slideMaster", "slideMasters/slideMaster1.xml"), ("slide", "slides/slide1.xml"), ("theme", "theme/theme1.xml")])),
        ("ppt/presentation.xml", format!(r#"<p:presentation {NS} rtl="{flag}" saveSubsetFonts="1"><p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst><p:sldIdLst><p:sldId id="256" r:id="rId2"/></p:sldIdLst><p:sldSz cx="12192000" cy="6858000"/><p:notesSz cx="6858000" cy="9144000"/></p:presentation>"#)),
        ("ppt/slides/_rels/slide1.xml.rels", rels(&[("slideLayout", "../slideLayouts/slideLayout1.xml")])),
        ("ppt/slides/slide1.xml", format!(r#"<p:sld {NS}><p:cSld><p:spTree>{TOP}{}{}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>"#, shape(2, "Title 1", r#"type="ctrTitle""#, None, plain), shape(3, "Subtitle 2", r#"type="subTitle" idx="1""#, None, plain))),
        ("ppt/slideLayouts/_rels/slideLayout1.xml.rels", rels(&[("slideMaster", "../slideMasters/slideMaster1.xml")])),
        ("ppt/slideLayouts/_rels/slideLayout2.xml.rels", rels(&[("slideMaster", "../slideMasters/slideMaster1.xml")])),
        ("ppt/slideLayouts/slideLayout1.xml", layout("title", "Title Slide", shape(2, "Title 1", r#"type="ctrTitle""#, Some([1524000, 1122363, 9144000, 2387600]), &centre("b", 6000)) + &shape(3, "Subtitle 2", r#"type="subTitle" idx="1""#, Some([1524000, 3602038, 9144000, 1655762]), &centre("t", 2400)))),
        ("ppt/slideLayouts/slideLayout2.xml", layout("obj", "Title and Content", shape(2, "Title 1", r#"type="title""#, None, plain) + &shape(3, "Content Placeholder 2", r#"idx="1""#, None, plain))),
        ("ppt/slideMasters/_rels/slideMaster1.xml.rels", rels(&[("slideLayout", "../slideLayouts/slideLayout1.xml"), ("slideLayout", "../slideLayouts/slideLayout2.xml"), ("theme", "../theme/theme1.xml")])),
        ("ppt/slideMasters/slideMaster1.xml", format!(r#"<p:sldMaster {NS}><p:cSld><p:bg><p:bgRef idx="1001"><a:schemeClr val="bg1"/></p:bgRef></p:bg><p:spTree>{TOP}{}{}</p:spTree></p:cSld><p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/><p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rId1"/><p:sldLayoutId id="2147483650" r:id="rId2"/></p:sldLayoutIdLst><p:txStyles><p:titleStyle><a:lvl1pPr algn="{algn}" defTabSz="914400" rtl="{flag}"><a:lnSpc><a:spcPct val="90000"/></a:lnSpc><a:buNone/><a:defRPr sz="4400"><a:solidFill><a:schemeClr val="tx1"/></a:solidFill><a:latin typeface="+mj-lt"/><a:cs typeface="+mj-cs"/></a:defRPr></a:lvl1pPr></p:titleStyle><p:bodyStyle>{levels}</p:bodyStyle><p:otherStyle/></p:txStyles></p:sldMaster>"#, shape(2, "Title 1", r#"type="title""#, Some(title), r#"<a:bodyPr anchor="ctr"><a:normAutofit/></a:bodyPr><a:lstStyle/>"#), shape(3, "Text 2", r#"type="body" idx="1""#, Some(body), "<a:bodyPr><a:normAutofit/></a:bodyPr><a:lstStyle/>"))),
        ("ppt/theme/theme1.xml", format!(r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="Blank"><a:themeElements><a:clrScheme name="Blank">{colours}</a:clrScheme><a:fontScheme name="Blank"><a:majorFont>{font}</a:majorFont><a:minorFont>{font}</a:minorFont></a:fontScheme><a:fmtScheme name="Blank"><a:fillStyleLst>{fill}{fill}{fill}</a:fillStyleLst><a:lnStyleLst>{}{}{}</a:lnStyleLst><a:effectStyleLst>{none}{none}{none}</a:effectStyleLst><a:bgFillStyleLst>{fill}{fill}{fill}</a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>"#, line(6350), line(12700), line(19050))),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parts_are_sound_and_all_there() {
        for r in [false, true] {
            for p in [doc(r), sheet(r), slides(r)] {
                let names: Vec<&str> = p.iter().map(|x| x.0).collect();
                for (n, t) in &p {
                    let x = roxmltree::Document::parse(t).unwrap_or_else(|e| panic!("{n}: {e}"));
                    // every link leads to a part, and every part has its type
                    let dir = n.split("_rels/").next().unwrap();
                    for to in x.descendants().filter(|d| d.has_tag_name(("http://schemas.openxmlformats.org/package/2006/relationships", "Relationship"))).filter_map(|d| d.attribute("Target")) {
                        let at = match to.strip_prefix("../") {
                            Some(t) => format!("ppt/{t}"),
                            None => format!("{dir}{to}"),
                        };
                        assert!(names.contains(&at.as_str()), "{n} -> {at}");
                    }
                    assert!(n.starts_with('[') || n.contains("_rels/") || p[0].1.contains(&format!("\"/{n}\"")), "{n}");
                }
                assert_eq!(p[0].1.matches("<Override").count(), names.iter().filter(|n| !n.starts_with('[') && !n.contains("_rels/")).count());
            }
        }
        // for trying them in an office suite: KLASOR_BLANKS=folder cargo test
        if let Some(d) = std::env::var_os("KLASOR_BLANKS") {
            for (r, l) in [(false, "en"), (true, "he")] {
                for (p, e) in [(doc(r), "docx"), (sheet(r), "xlsx"), (slides(r), "pptx")] {
                    std::fs::write(std::path::Path::new(&d).join(format!("{l}.{e}")), pack(&p)).unwrap();
                }
            }
        }
    }
}
