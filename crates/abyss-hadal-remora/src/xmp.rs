// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The two XMP fields Remora owns, `xmp:Rating` and `dc:subject` (keywords), read from and
//! written into the text of an XMP packet.
//!
//! Edits are cuts in the original text at byte ranges the parser gives, not a parse and a
//! rewrite, so everything other tools stored (develop settings, comments, layout) stays byte for
//! byte.

use roxmltree::{Document, Node};
use std::ops::Range;

const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const XMP: &str = "http://ns.adobe.com/xap/1.0/";
const DC: &str = "http://purl.org/dc/elements/1.1/";

/// A packet with no fields yet.
const EMPTY: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about="">
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>
"#;

/// What Remora reads from a sidecar.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Meta {
    /// 1 to 5 stars; 0 is unrated; -1 is "rejected", which some tools write.
    pub rating: i8,
    /// Keywords, in file order.
    pub tags: Vec<String>,
}

impl Meta {
    /// Whether `tag` is set, ignoring case.
    pub fn has_tag(&self, tag: &str) -> bool {
        let t = tag.to_lowercase();
        self.tags.iter().any(|x| x.to_lowercase() == t)
    }
}

pub fn read(text: &str) -> Result<Meta, String> {
    let doc = parse(text)?;
    let mut m = Meta::default();
    for d in descriptions(&doc)? {
        if let Some(r) = rating_text(d) {
            let n: f64 = r.trim().parse().map_err(|_| format!("xmp:Rating is {r:?}, not a number"))?;
            m.rating = n.clamp(-1.0, 5.0).round() as i8;
        }
        for li in subjects(d).flat_map(|s| s.descendants()).filter(|n| n.has_tag_name((RDF, "li"))) {
            let t: String = li.descendants().filter(|n| n.is_text()).filter_map(|n| n.text()).collect();
            let t = t.trim();
            if !t.is_empty() && !m.has_tag(t) {
                m.tags.push(t.to_string());
            }
        }
    }
    Ok(m)
}

/// `text` (or an empty packet) with its rating and tags changed to `want`. Fields that already
/// match are not touched. Fails rather than return text that does not read back as `want`.
pub fn write(text: Option<&str>, want: &Meta) -> Result<String, String> {
    let mut out = text.unwrap_or(EMPTY).to_string();
    let have = read(&out)?;
    if have.rating != want.rating {
        out = set_rating(&out, want.rating)?;
    }
    if have.tags != want.tags {
        out = set_tags(&out, &want.tags)?;
    }
    match read(&out) {
        Ok(m) if m == *want => Ok(out),
        _ => Err("cannot edit this XMP safely: its rating or keywords are stored in a form Remora does not know".into()),
    }
}

fn parse(text: &str) -> Result<Document<'_>, String> {
    Document::parse(text).map_err(|e| format!("not valid XML: {e}"))
}

/// The top-level `rdf:Description` blocks. Nested ones belong to structured fields.
fn descriptions<'a>(doc: &'a Document<'a>) -> Result<Vec<Node<'a, 'a>>, String> {
    let rdf = doc.descendants().find(|n| n.has_tag_name((RDF, "RDF"))).ok_or("not XMP: no rdf:RDF element")?;
    Ok(rdf.children().filter(|n| n.has_tag_name((RDF, "Description"))).collect())
}

fn rating_text<'a>(d: Node<'a, 'a>) -> Option<&'a str> {
    d.attribute((XMP, "Rating")).or_else(|| rating_elements(d).next().map(|n| n.text().unwrap_or("0")))
}

fn rating_elements<'a>(d: Node<'a, 'a>) -> impl Iterator<Item = Node<'a, 'a>> {
    d.children().filter(|n| n.has_tag_name((XMP, "Rating")))
}

fn subjects<'a>(d: Node<'a, 'a>) -> impl Iterator<Item = Node<'a, 'a>> {
    d.children().filter(|n| n.has_tag_name((DC, "subject")))
}

fn set_rating(text: &str, rating: i8) -> Result<String, String> {
    let doc = parse(text)?;
    let element = format!(r#"<xmp:Rating xmlns:xmp="{XMP}">{rating}</xmp:Rating>"#);
    let mut cuts: Vec<(Range<usize>, String)> = vec![];
    for d in descriptions(&doc)? {
        cuts.extend(
            d.attributes().filter(|a| a.namespace() == Some(XMP) && a.name() == "Rating").map(|a| (a.range_value(), rating.to_string())),
        );
        cuts.extend(rating_elements(d).map(|n| (n.range(), element.clone())));
    }
    if cuts.is_empty() {
        return insert(text, &element);
    }
    Ok(apply(text, cuts))
}

fn set_tags(text: &str, tags: &[String]) -> Result<String, String> {
    let doc = parse(text)?;
    let items: String = tags.iter().map(|t| format!("<rdf:li>{}</rdf:li>", escape(t))).collect();
    let element = match tags {
        [] => String::new(),
        _ => format!(r#"<dc:subject xmlns:dc="{DC}" xmlns:rdf="{RDF}"><rdf:Bag>{items}</rdf:Bag></dc:subject>"#),
    };
    let mut cuts: Vec<(Range<usize>, String)> =
        descriptions(&doc)?.into_iter().flat_map(subjects).map(|n| (n.range(), String::new())).collect();
    match cuts.first_mut() {
        Some(first) => first.1 = element,
        None => return insert(text, &element),
    }
    Ok(apply(text, cuts))
}

/// Puts `element` first inside the first top-level Description, adding one if there is none.
fn insert(text: &str, element: &str) -> Result<String, String> {
    let doc = parse(text)?;
    if let Some(d) = descriptions(&doc)?.first() {
        return Ok(insert_in(text, *d, &format!("\n   {element}")));
    }
    let rdf = doc.descendants().find(|n| n.has_tag_name((RDF, "RDF"))).ok_or("not XMP: no rdf:RDF element")?;
    let block = format!("\n  <rdf:Description xmlns:rdf=\"{RDF}\" rdf:about=\"\">\n   {element}\n  </rdf:Description>");
    Ok(insert_in(text, rdf, &block))
}

/// `what` as the first child of `n`, opening `n` up if it is an empty element.
fn insert_in(text: &str, n: Node<'_, '_>, what: &str) -> String {
    let r = n.range();
    let src = &text[r.clone()];
    if let Some(c) = n.first_child() {
        return apply(text, vec![(c.range().start..c.range().start, what.into())]);
    }
    if let Some(open) = src.strip_suffix("/>") {
        let name = src[1..].split(|c: char| c.is_whitespace() || c == '/' || c == '>').next().unwrap_or_default();
        return apply(text, vec![(r.start + open.len()..r.end, format!(">{what}\n</{name}>"))]);
    }
    let at = r.start + src.rfind("</").unwrap_or(src.len());
    apply(text, vec![(at..at, format!("{what}\n"))])
}

/// Replaces each range, last first so earlier ranges stay valid.
fn apply(text: &str, mut cuts: Vec<(Range<usize>, String)>) -> String {
    cuts.sort_by_key(|(r, _)| std::cmp::Reverse(r.start));
    let mut out = text.to_string();
    for (r, with) in cuts {
        out.replace_range(r, &with);
    }
    out
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(rating: i8, tags: &[&str]) -> Meta {
        Meta { rating, tags: tags.iter().map(|t| t.to_string()).collect() }
    }

    /// As Lightroom and Camera Raw write it: the rating is an attribute.
    const ADOBE: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/" x:xmptk="Adobe XMP Core 7.0">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmlns:dc="http://purl.org/dc/elements/1.1/"
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
   xmp:Rating="3"
   crs:Exposure2012="+0.35">
   <!-- keep me -->
   <dc:subject>
    <rdf:Bag>
     <rdf:li>sea &amp; sky</rdf:li>
     <rdf:li>final</rdf:li>
    </rdf:Bag>
   </dc:subject>
   <crs:ToneCurve><rdf:Seq><rdf:li>0, 0</rdf:li></rdf:Seq></crs:ToneCurve>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>
"#;

    #[test]
    fn reads_attribute_rating_and_keywords_only() {
        assert_eq!(read(ADOBE).unwrap(), meta(3, &["sea & sky", "final"]));
    }

    #[test]
    fn a_rating_change_touches_nothing_else() {
        let out = write(Some(ADOBE), &meta(5, &["sea & sky", "final"])).unwrap();
        assert_eq!(out, ADOBE.replace("xmp:Rating=\"3\"", "xmp:Rating=\"5\""));
    }

    #[test]
    fn a_tag_change_keeps_every_other_field() {
        let out = write(Some(ADOBE), &meta(3, &["a<b"])).unwrap();
        for kept in ["crs:Exposure2012=\"+0.35\"", "<!-- keep me -->", "<crs:ToneCurve><rdf:Seq><rdf:li>0, 0</rdf:li></rdf:Seq>"] {
            assert!(out.contains(kept), "{out}");
        }
        assert_eq!(read(&out).unwrap().tags, ["a<b"]);
        let none = write(Some(&out), &meta(3, &[])).unwrap();
        assert!(!none.contains("subject"), "{none}");
    }

    #[test]
    fn starts_a_new_packet() {
        let out = write(None, &meta(4, &["x"])).unwrap();
        assert_eq!(read(&out).unwrap(), meta(4, &["x"]));
    }

    /// Element ratings, foreign prefixes, an empty Description, one with a start and end tag but
    /// no content, and no Description at all.
    #[test]
    fn edits_other_shapes() {
        let wrap = |inner: &str| format!(r#"<q:RDF xmlns:q="{RDF}" xmlns:p="{XMP}">{inner}</q:RDF>"#);
        for inner in [
            "<q:Description q:about=''><p:Rating>2.0</p:Rating></q:Description>",
            "<q:Description q:about='a>b'/>",
            "<q:Description q:about=''></q:Description>",
            "",
            "<q:Description q:about='' p:Rating='1'/><q:Description q:about=''><p:Rating>1</p:Rating></q:Description>",
        ] {
            let out = write(Some(&wrap(inner)), &meta(5, &["t"])).unwrap_or_else(|e| panic!("{inner}: {e}"));
            assert_eq!(read(&out).unwrap(), meta(5, &["t"]), "{out}");
        }
    }

    #[test]
    fn a_byte_order_mark_does_not_shift_the_cut() {
        let src = format!("\u{feff}{ADOBE}");
        assert_eq!(write(Some(&src), &meta(1, &["sea & sky", "final"])).unwrap(), src.replace("Rating=\"3\"", "Rating=\"1\""));
    }

    #[test]
    fn refuses_what_is_not_xmp() {
        assert!(read("<a/>").unwrap_err().contains("not XMP"));
        assert!(read("nope").unwrap_err().contains("not valid XML"));
        assert!(write(Some("<a/>"), &meta(1, &[])).is_err());
    }
}
