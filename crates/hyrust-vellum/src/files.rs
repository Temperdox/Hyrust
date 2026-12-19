//! A story file read into a chapter's HTML (before [`crate::reader_html`]):
//! plain text, HTML, RTF, and the zipped kinds, EPUB, DOCX and ODT.
//!
//! What a file is comes from its own first bytes before its type or name:
//! FurAffinity and SoFurry serve story files as `application/octet-stream`
//! often enough that believing the type picks the wrong reader (old
//! Vellum's `file_to_html`).

use std::io::{Cursor, Read};
use std::sync::LazyLock;

use regex::Regex;

use crate::clean::text_to_html;

/// The largest file read (unpacked parts included).
const LARGEST: u64 = 64 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum FileError {
    /// PDF is not read yet (it needs a library not yet vetted).
    Pdf,
    /// A zip that is none of EPUB, DOCX or ODT, or one that would not open.
    Unreadable(String),
    TooLarge,
}

impl std::fmt::Display for FileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FileError::Pdf => write!(f, "PDF files cannot be read yet: save the story's page, or use its EPUB, DOCX, ODT, RTF or text download"),
            FileError::Unreadable(why) => write!(f, "that file could not be read: {why}"),
            FileError::TooLarge => write!(f, "that file is over 64 MB"),
        }
    }
}

impl std::error::Error for FileError {}

/// A story file's text as HTML. `mime` and `name` only break the ties its
/// bytes cannot.
pub fn file_to_html(data: &[u8], mime: &str, name: &str) -> Result<String, FileError> {
    if data.len() as u64 > LARGEST {
        return Err(FileError::TooLarge);
    }
    let (m, n) = (mime.to_ascii_lowercase(), name.to_ascii_lowercase());
    if data.starts_with(b"%PDF") || m.contains("pdf") || n.ends_with(".pdf") {
        return Err(FileError::Pdf);
    }
    if data.starts_with(b"PK") {
        return zip_to_html(data);
    }
    if data.starts_with(b"{\\rtf") || m.contains("rtf") || n.ends_with(".rtf") {
        return Ok(rtf_to_html(data));
    }
    let raw = decode_text(data);
    Ok(if looks_html(&raw) { raw } else { text_to_html(&raw) })
}

/// An HTML document, as against prose holding an angle bracket ("<gasp>"
/// is not a document; two closing paragraph tags are).
fn looks_html(raw: &str) -> bool {
    static DOC: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<(?:!doctype\s+html|html|body)\b").unwrap());
    static BLOCKS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)</p>|</div>|<br\s*/?>").unwrap());
    DOC.is_match(raw) || BLOCKS.find_iter(raw).take(2).count() >= 2
}

/// Windows-1252's characters at 0x80 to 0x9F (the rest are Latin-1's).
const CP1252: [char; 32] = [
    '\u{20ac}', '\u{81}', '\u{201a}', '\u{192}', '\u{201e}', '\u{2026}', '\u{2020}', '\u{2021}', '\u{2c6}', '\u{2030}', '\u{160}', '\u{2039}', '\u{152}', '\u{8d}', '\u{17d}', '\u{8f}',
    '\u{90}', '\u{2018}', '\u{2019}', '\u{201c}', '\u{201d}', '\u{2022}', '\u{2013}', '\u{2014}', '\u{2dc}', '\u{2122}', '\u{161}', '\u{203a}', '\u{153}', '\u{9d}', '\u{17e}', '\u{178}',
];

fn cp1252(data: &[u8]) -> String {
    data.iter().map(|&b| if (0x80..0xa0).contains(&b) { CP1252[usize::from(b - 0x80)] } else { char::from(b) }).collect()
}

/// Bytes made text without losing the punctuation: UTF-8 (its mark
/// dropped), else Windows-1252, which Word writes as often as not and
/// which holds a story's curly quotes and dashes.
pub fn decode_text(data: &[u8]) -> String {
    let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    match std::str::from_utf8(data) {
        Ok(s) => s.to_string(),
        Err(_) => cp1252(data),
    }
}

/// RTF's prose, best effort: the header groups and control words go,
/// `\par` ends a paragraph, both escapes for other characters are read.
pub fn rtf_to_html(data: &[u8]) -> String {
    static GROUPS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\{(?:\\\*)?\\(?:fonttbl|colortbl|stylesheet|info|generator|pict|object|themedata|colorschememapping|latentstyles|datastore)[^{}]*(?:\{[^{}]*\}[^{}]*)*\}").unwrap()
    });
    static HEX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\'([0-9a-fA-F]{2})").unwrap());
    static UNI: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\u(-?\d+)\s*\??").unwrap());
    static PAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\(?:par|line|pard|sect|page)\b ?").unwrap());
    static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\[a-zA-Z]+-?\d* ?").unwrap());
    let s: String = data.iter().map(|&b| char::from(b)).collect();
    let s = GROUPS.replace_all(&s, "");
    let s = HEX.replace_all(&s, |c: &regex::Captures| u8::from_str_radix(&c[1], 16).map(|b| cp1252(&[b])).unwrap_or_default());
    let s = UNI.replace_all(&s, |c: &regex::Captures| {
        let n: i64 = c[1].parse().unwrap_or(0);
        char::from_u32(n.rem_euclid(0x10000) as u32).map(String::from).unwrap_or_default()
    });
    let s = PAR.replace_all(&s, "\n");
    let s = WORD.replace_all(&s, "");
    let s = s.replace("\\\\", "\u{0}").replace("\\{", "\u{1}").replace("\\}", "\u{2}");
    let s: String = s.chars().filter(|c| *c != '{' && *c != '}').collect();
    text_to_html(&s.replace('\u{0}', "\\").replace('\u{1}', "{").replace('\u{2}', "}"))
}

struct Zip(zip::ZipArchive<Cursor<Vec<u8>>>);

impl Zip {
    fn names(&self) -> Vec<String> {
        self.0.file_names().filter_map(|n| n.ok().map(|n| n.into_owned())).collect()
    }

    fn read(&mut self, name: &str) -> Option<String> {
        let f = self.0.by_name(name).ok()?;
        let mut out = Vec::new();
        f.take(LARGEST).read_to_end(&mut out).ok()?;
        Some(String::from_utf8_lossy(&out).into_owned())
    }
}

/// A zipped story: DOCX, ODT or EPUB, by what is inside.
fn zip_to_html(data: &[u8]) -> Result<String, FileError> {
    let z = zip::ZipArchive::new(Cursor::new(data.to_vec())).map_err(|e| FileError::Unreadable(e.to_string()))?;
    let mut z = Zip(z);
    let names = z.names();
    if names.iter().any(|n| n == "word/document.xml") {
        return Ok(docx_to_html(&z.read("word/document.xml").unwrap_or_default()));
    }
    // an EPUB holds a .opf as well: only without one is it OpenDocument
    let opf = names.iter().find(|n| n.to_ascii_lowercase().ends_with(".opf")).cloned();
    if names.iter().any(|n| n == "content.xml") && opf.is_none() {
        return Ok(odt_to_html(&z.read("content.xml").unwrap_or_default()));
    }
    let html = epub_to_html(&mut z, &names, opf.as_deref());
    if html.trim().is_empty() {
        return Err(FileError::Unreadable("it is not an EPUB, DOCX or ODT file".into()));
    }
    Ok(html)
}

fn paragraphs(paras: &[String]) -> String {
    paras.iter().map(|p| format!("<p>{}</p>", html_escape::encode_text(p))).collect()
}

/// A DOCX's prose: each `<w:p>` a paragraph, its `<w:t>`s its text.
fn docx_to_html(xml: &str) -> String {
    static RUN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<w:t(?:\s[^>]*)?>(.*?)</w:t>").unwrap());
    let paras: Vec<String> = xml
        .split("</w:p>")
        .map(|block| RUN.captures_iter(block).map(|c| c[1].to_string()).collect::<String>())
        .map(|run| html_escape::decode_html_entities(&run).trim().to_string())
        .filter(|p| !p.is_empty())
        .collect();
    paragraphs(&paras)
}

/// An ODT's prose: `<text:p>` and `<text:h>` are its paragraphs.
fn odt_to_html(xml: &str) -> String {
    static BODY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<office:body[^>]*>").unwrap());
    static ENDS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"</text:[ph]>").unwrap());
    static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]+>").unwrap());
    let body = BODY.split(xml).last().unwrap_or("");
    let paras: Vec<String> = ENDS
        .split(body)
        .map(|block| html_escape::decode_html_entities(&TAG.replace_all(block, "")).trim().to_string())
        .filter(|p| !p.is_empty())
        .collect();
    paragraphs(&paras)
}

/// An EPUB's pages in its reading order (the `.opf`'s spine), each page's
/// body; pages with almost no text (covers, contents) are left out.
fn epub_to_html(z: &mut Zip, names: &[String], opf: Option<&str>) -> String {
    static ITEM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)<item\b[^>]*>"#).unwrap());
    static ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)\bid="([^"]+)""#).unwrap());
    static HREF: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)\bhref="([^"]+)""#).unwrap());
    static SPINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)<itemref\b[^>]*\bidref="([^"]+)""#).unwrap());
    static BODY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<body[^>]*>(.*?)</body>").unwrap());
    static PAGE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\.x?html?$").unwrap());
    let mut order: Vec<String> = names.iter().filter(|n| PAGE.is_match(n)).cloned().collect();
    if let Some(opf) = opf
        && let Some(o) = z.read(opf)
    {
        let base = opf.rsplit_once('/').map(|(b, _)| b).unwrap_or("");
        let ids: std::collections::HashMap<String, String> = ITEM
            .find_iter(&o)
            .filter_map(|m| Some((ID.captures(m.as_str())?[1].to_string(), HREF.captures(m.as_str())?[1].to_string())))
            .collect();
        let ordered: Vec<String> = SPINE
            .captures_iter(&o)
            .filter_map(|c| {
                let href = ids.get(&c[1])?;
                let full = if base.is_empty() { href.clone() } else { format!("{base}/{href}") };
                names.iter().find(|n| **n == full || n.ends_with(&format!("/{href}")) || *n == href).cloned()
            })
            .collect();
        if !ordered.is_empty() {
            order = ordered;
        }
    }
    let mut parts = Vec::new();
    for n in order {
        let Some(page) = z.read(&n) else { continue };
        let body = BODY.captures(&page).map_or(page.clone(), |c| c[1].to_string());
        if crate::clean::text_of(&body).trim().chars().count() < 20 {
            continue;
        }
        parts.push(body.trim().to_string());
    }
    parts.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn zipped(files: &[(&str, &str)]) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, body) in files {
            w.start_file(*name, zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored)).unwrap();
            w.write_all(body.as_bytes()).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    #[test]
    fn windows_text_keeps_its_curly_quotes() {
        assert_eq!(decode_text(b"\x93Hi\x94 \x96 ok"), "\u{201c}Hi\u{201d} \u{2013} ok");
        assert_eq!(decode_text("\u{feff}plain".as_bytes()), "plain");
    }

    #[test]
    fn text_and_html_files() {
        assert_eq!(file_to_html(b"one\n\ntwo", "", "a.txt").unwrap(), "<p>one</p><p>two</p>");
        assert_eq!(file_to_html(b"<p>a</p><p>b</p>", "", "").unwrap(), "<p>a</p><p>b</p>");
        assert_eq!(file_to_html(b"%PDF-1.4", "", "").unwrap_err(), FileError::Pdf);
    }

    #[test]
    fn rtf_prose_comes_through() {
        let rtf = br"{\rtf1\ansi{\fonttbl{\f0 Times;}}\f0 Hello \'93world\'94\par Second\u8212? line}";
        assert_eq!(rtf_to_html(rtf), "<p>Hello \u{201c}world\u{201d}</p><p>Second\u{2014} line</p>");
    }

    #[test]
    fn docx_odt_and_epub_are_told_apart_by_what_they_hold() {
        let docx = zipped(&[("word/document.xml", "<w:body><w:p><w:r><w:t>First</w:t></w:r><w:r><w:t xml:space=\"preserve\"> para</w:t></w:r></w:p><w:p><w:t>Second &amp; last</w:t></w:p></w:body>")]);
        assert_eq!(file_to_html(&docx, "", "").unwrap(), "<p>First para</p><p>Second &amp; last</p>");
        let odt = zipped(&[("content.xml", "<office:document><office:body><text:h>Title</text:h><text:p>Body <text:span>text</text:span></text:p></office:body></office:document>")]);
        assert_eq!(file_to_html(&odt, "", "").unwrap(), "<p>Title</p><p>Body text</p>");
        let page = |t: &str| format!("<html><body><p>{t} with enough words to be a page</p></body></html>");
        let epub = zipped(&[
            ("OEBPS/content.opf", r#"<package><manifest><item id="b" href="two.xhtml"/><item href="one.xhtml" id="a"/><item id="c" href="cover.xhtml"/></manifest><spine><itemref idref="c"/><itemref idref="a"/><itemref idref="b"/></spine></package>"#),
            ("OEBPS/content.xml", "not opendocument"),
            ("OEBPS/cover.xhtml", "<html><body><img/></body></html>"),
            ("OEBPS/two.xhtml", &page("Second")),
            ("OEBPS/one.xhtml", &page("First")),
        ]);
        let html = file_to_html(&epub, "", "").unwrap();
        assert_eq!(html, "<p>First with enough words to be a page</p>\n<p>Second with enough words to be a page</p>");
        assert!(matches!(file_to_html(&zipped(&[("x.bin", "x")]), "", ""), Err(FileError::Unreadable(_))));
    }
}
