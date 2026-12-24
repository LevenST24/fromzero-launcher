//! Lightweight text extraction for Office Open XML packages (PPTX / DOCX / XLSX).
//! These formats are ZIP archives; we only read the relevant XML parts.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use zip::ZipArchive;

use super::PreviewKind;

const MAX_SLIDES: usize = 12;
const MAX_CHARS: usize = 6000;
const MAX_ROWS: usize = 40;
const MAX_COLUMNS: usize = 12;
const MAX_ENTRY_BYTES: u64 = 2 * 1024 * 1024;
/// Styles come before the text that needs them, and old workbooks that were
/// copied from others for years have a lot of them.
const MAX_STYLES_BYTES: u64 = 16 * 1024 * 1024;
/// Far more text than people keep in a workbook. A small file can unpack to
/// many gigabytes, and selecting it must not use up the memory.
const MAX_STRINGS_BYTES: u64 = 64 * 1024 * 1024;

/// Decode XML character references. Files made with Python (openpyxl, pandas)
/// write every Chinese character as one: "&#22995;".
fn decode_xml_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        // The longest is "&#1114111;". Looking further for each "&" would take
        // forever in a text full of them.
        let end = rest.bytes().take(12).position(|b| b == b';').unwrap_or(0);
        let decoded = match rest.get(1..end).unwrap_or_default() {
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "amp" => Some('&'),
            name => name
                .strip_prefix('#')
                .and_then(|n| match n.strip_prefix(['x', 'X']) {
                    Some(hex) => u32::from_str_radix(hex, 16).ok(),
                    None => n.parse().ok(),
                })
                .and_then(char::from_u32),
        };
        let done = if decoded.is_some() { end + 1 } else { 1 };
        out.push(decoded.unwrap_or('&'));
        rest = &rest[done..];
    }
    out + rest
}

fn strip_inner_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}

/// One XML element: its attributes and what is between its tags, both as they
/// stand in the source.
#[derive(Debug, PartialEq)]
struct Element<'a> {
    attributes: &'a str,
    inner: &'a str,
}

impl<'a> Element<'a> {
    /// The value as it stands in the source, not decoded.
    fn attribute(&self, name: &str) -> Option<&'a str> {
        let mut rest = self.attributes;
        loop {
            let (key, after) = rest.split_once('=')?;
            let after = after.trim_start();
            let quote = after.chars().next().filter(|c| ['"', '\''].contains(c))?;
            let (value, next) = after[1..].split_once(quote)?;
            if key.trim() == name {
                return Some(value);
            }
            rest = next;
        }
    }
}

/// Every element whose local name equals `local_tag` (supports prefixes such
/// as `a:t`, `w:t`). Elements of the same name are never nested in the parts
/// read here. One cut off by the end of `xml` is left out.
fn elements<'a>(xml: &'a str, local_tag: &str) -> Vec<Element<'a>> {
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(rel) = xml[i..].find('<') {
        let name_start = i + rel + 1;
        // Closing tags, comments, PI and CDATA have no name here.
        let name_end = xml[name_start..]
            .find([' ', '\t', '\n', '\r', '>', '/', '!', '?'])
            .map_or(xml.len(), |n| name_start + n);
        i = name_end;
        let full_name = &xml[name_start..name_end];
        if full_name.rsplit(':').next() != Some(local_tag) {
            continue;
        }
        let Some(gt) = xml[name_end..].find('>').map(|n| name_end + n) else {
            break;
        };
        let attributes = &xml[name_end..gt];
        i = gt + 1;
        let inner = if attributes.ends_with('/') {
            ""
        } else {
            let close = format!("</{full_name}>");
            let Some(end) = xml[i..].find(&close).map(|n| i + n) else {
                continue;
            };
            let inner = &xml[i..end];
            i = end + close.len();
            inner
        };
        out.push(Element { attributes, inner });
    }
    out
}

/// The text of every element whose local name equals `local_tag`.
fn extract_tag_texts(xml: &str, local_tag: &str) -> Vec<String> {
    elements(xml, local_tag)
        .iter()
        .map(|e| decode_xml_entities(&strip_inner_tags(e.inner)))
        .filter(|text| !text.is_empty())
        .collect()
}

/// The start of an entry: all of it, unless it is larger than MAX_ENTRY_BYTES.
fn read_zip_entry_string<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
) -> Option<String> {
    read_zip_entry_start(archive, name, MAX_ENTRY_BYTES)
}

fn read_zip_entry_start<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
    max: u64,
) -> Option<String> {
    let file = archive.by_name(name).ok()?;
    let mut buf = Vec::new();
    file.take(max).read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// The container of the formats before 2007.
pub const OLD_OFFICE: &[u8] = b"\xD0\xCF\x11\xE0";

/// A new document with a password is put into the old container too. Whether
/// this is one that was old all along and only renamed, by the names in the
/// container's list of contents.
fn is_old_document(file: &mut std::fs::File) -> bool {
    let mut read = |at: u64, len: u64| {
        let mut bytes = Vec::new();
        file.seek(SeekFrom::Start(at)).ok()?;
        file.by_ref().take(len).read_to_end(&mut bytes).ok()?;
        Some(bytes)
    };
    let Some(Ok(header)) = read(0, 512).map(<[u8; 512]>::try_from) else {
        return false;
    };
    let sector = 1u64 << u16::from_le_bytes([header[30], header[31]]).min(16);
    let list = u32::from_le_bytes([header[48], header[49], header[50], header[51]]);
    let list = read((u64::from(list) + 1) * sector, 4096).unwrap_or_default();
    let names = ["WordDocument", "Workbook", "Book", "PowerPoint Document"];
    let names = names.map(|n| n.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
    let names = names.map(Vec::from_iter);
    list.chunks(128)
        .any(|entry| names.iter().any(|name| entry.starts_with(name)))
}

/// Which kind of document a package holds, whatever it is called; `named` if
/// that cannot be told.
pub fn kind_of_package(path: &Path, named: PreviewKind) -> PreviewKind {
    let kinds = [
        (PreviewKind::OfficeDocx, "word/"),
        (PreviewKind::OfficeXlsx, "xl/"),
        (PreviewKind::OfficePptx, "ppt/"),
    ];
    let archive = open_package(path);
    let holds = |folder| {
        let archive = archive.as_ref();
        archive.is_ok_and(|a| a.file_names().any(|name| name.starts_with(folder)))
    };
    let found = kinds.iter().filter(|(_, folder)| holds(folder));
    let found: Vec<_> = found.map(|(kind, _)| *kind).collect();
    match found.first() {
        Some(first) if !found.contains(&named) => *first,
        _ => named,
    }
}

const INCOMPLETE: &str = "文件不完整，或不是这种格式";

/// However large a file is, only its table of contents and the parts with the
/// text are read: what makes presentations big are their pictures and videos.
fn open_package(path: &Path) -> Result<ZipArchive<std::fs::File>, String> {
    let mut file = std::fs::File::open(path).map_err(|e| super::read_error(&e, super::GONE))?;
    let mut start = [0; 8];
    if file.read_exact(&mut start).is_ok() && start.starts_with(OLD_OFFICE) {
        return Err(if is_old_document(&mut file) {
            "这是旧版 Office 文件（doc、xls 或 ppt）"
        } else {
            "文件可能加了密码"
        }
        .to_string());
    }
    // Explorer's menu for a new document makes one of no length.
    if file.metadata().is_ok_and(|m| m.len() == 0) {
        return Err("文件是空的".to_string());
    }
    // Only its last 64 KB can say where the table of contents is. ZipArchive
    // would look for that through all of a half-copied presentation.
    let size = file.metadata().map_or(0, |m| m.len());
    let mut end = Vec::new();
    let read = file
        .seek(SeekFrom::Start(size.saturating_sub(22 + 0xFFFF)))
        .and_then(|_| file.read_to_end(&mut end));
    if read.is_err() || !end.windows(4).any(|bytes| bytes == b"PK\x05\x06") {
        return Err(INCOMPLETE.to_string());
    }
    ZipArchive::new(file).map_err(|_| INCOMPLETE.to_string())
}

/// The end of the element whose name starts at `start`, others of that name
/// inside it included. None if it is cut off.
fn end_of(xml: &str, start: usize, full_name: &str) -> Option<usize> {
    let (mut depth, mut i) = (0, start);
    loop {
        let closing = xml[..i].ends_with('/');
        let gt = i + xml[i..].find('>')?;
        // Not a longer name that only begins the same.
        if !xml[i + full_name.len()..].starts_with(|c: char| c.is_ascii_alphanumeric()) {
            match (closing, xml[..gt].ends_with('/')) {
                (true, _) => depth -= 1,
                (false, false) => depth += 1,
                (false, true) => {}
            }
        }
        if depth == 0 {
            return Some(gt + 1);
        }
        i = gt;
        loop {
            i += xml[i..].find(full_name)?;
            if xml[..i].ends_with(['<', '/']) {
                break;
            }
            i += full_name.len();
        }
    }
}

/// The text of a Word document or a slide, one line per paragraph or table
/// row, about `max` bytes of it.
fn body_text(xml: &str, max: usize) -> String {
    let mut out = String::new();
    let mut line = String::new();
    // Tables can stand in the cells of others.
    let mut in_cells = 0usize;
    let mut i = 0;
    while let Some(rel) = xml[i..].find('<') {
        let tag = i + rel + 1;
        let closing = xml[tag..].starts_with('/');
        let name_start = tag + usize::from(closing);
        let name_end = xml[name_start..]
            .find([' ', '\t', '\n', '\r', '>', '/', '!', '?'])
            .map_or(xml.len(), |n| name_start + n);
        let Some(gt) = xml[name_end..].find('>').map(|n| name_end + n) else {
            break;
        };
        i = gt + 1;
        let full_name = &xml[name_start..name_end];
        let name = full_name.rsplit(':').next().unwrap_or_default();
        match (name, closing) {
            ("t", false) if !xml[..gt].ends_with('/') => {
                let end = xml[i..].find('<').map_or(xml.len(), |n| i + n);
                line.push_str(&decode_xml_entities(&xml[i..end]));
                i = end;
            }
            // Text boxes are written twice, the second time for old programs;
            // moved text also stands where it was; and tab stops are no tabs.
            ("Fallback" | "moveFrom" | "tabs" | "tabLst", false) => {
                match end_of(xml, name_start, full_name) {
                    Some(end) => i = end,
                    None => break,
                }
            }
            ("tab", false) => line.push(if in_cells > 0 { ' ' } else { '\t' }),
            ("p", _) | ("br" | "cr", false) if in_cells > 0 => {
                if !line.is_empty() && !line.ends_with([' ', '\t']) {
                    line.push(' ');
                }
            }
            ("p", _) | ("br" | "cr", false) => {
                if !line.trim().is_empty() {
                    out.push_str(line.trim());
                    out.push('\n');
                }
                line.clear();
            }
            ("tc", false) => in_cells += usize::from(!xml[..gt].ends_with('/')),
            ("tc", true) => {
                in_cells = in_cells.saturating_sub(1);
                line.truncate(line.trim_end_matches(' ').len());
                line.push('\t');
            }
            // Only the end is trimmed: the first cells may be empty.
            ("tr", true) if in_cells == 0 => {
                if !line.trim().is_empty() {
                    out.push_str(line.trim_end());
                    out.push('\n');
                }
                line.clear();
            }
            _ => {}
        }
        if out.len() + line.len() >= max {
            out.push_str(line.trim_end());
            out.push_str("\n…\n");
            return out;
        }
    }
    out
}

/// The parts that `document` lists as `<tag r:id="…">`, in its order: the
/// numbers in their file names only say in which order they were made.
fn parts_in_order<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    folder: &str,
    document: &str,
    tag: &str,
) -> Vec<String> {
    let links = format!("{folder}/_rels/{document}.rels");
    let links = read_zip_entry_string(archive, &links).unwrap_or_default();
    let links = elements(&links, "Relationship");
    let document = format!("{folder}/{document}");
    let document = read_zip_entry_string(archive, &document).unwrap_or_default();
    elements(&document, tag)
        .iter()
        .filter(|part| part.attribute("state").map_or(true, |s| s == "visible"))
        .filter_map(|part| {
            let id = part.attribute("r:id")?;
            let link = links.iter().find(|l| l.attribute("Id") == Some(id))?;
            let target = link.attribute("Target")?;
            Some(match target.strip_prefix('/') {
                Some(from_root) => from_root.to_string(),
                None => format!("{folder}/{target}"),
            })
        })
        .collect()
}

fn list_slide_names<R: Read + Seek>(archive: &mut ZipArchive<R>) -> Vec<String> {
    let slides = parts_in_order(archive, "ppt", "presentation.xml", "sldId");
    if !slides.is_empty() {
        return slides;
    }
    let mut slides: Vec<_> = archive
        .file_names()
        .filter(|name| name.starts_with("ppt/slides/slide") && name.ends_with(".xml"))
        .map(str::to_string)
        .collect();
    slides.sort_by_key(|name| {
        let number = name.trim_start_matches("ppt/slides/slide");
        number.trim_end_matches(".xml").parse().unwrap_or(0u32)
    });
    slides
}

/// Build a human-readable PPTX preview (per-slide body text).
pub fn preview_pptx(path: &Path) -> Result<String, String> {
    let mut archive = open_package(path)?;

    let slide_names = list_slide_names(&mut archive);
    if slide_names.is_empty() {
        return Ok("（未找到幻灯片内容）".to_string());
    }

    let total = slide_names.len();
    let mut out = String::new();
    out.push_str(&format!("📑 PowerPoint · 共 {} 页\n", total));

    for (idx, slide_name) in slide_names.iter().take(MAX_SLIDES).enumerate() {
        if out.len() >= MAX_CHARS {
            break;
        }
        let Some(xml) = read_zip_entry_string(&mut archive, slide_name) else {
            continue;
        };
        out.push_str(&format!("\n── 第 {} 页 ──\n", idx + 1));
        let text = body_text(&xml, MAX_CHARS.saturating_sub(out.len()));
        out.push_str(if text.is_empty() {
            "（无文本内容）\n"
        } else {
            &text
        });
    }

    if total > MAX_SLIDES {
        out.push_str(&format!("\n… 另有 {} 页未显示", total - MAX_SLIDES));
    }

    Ok(out.trim_end().to_string())
}

/// DOCX body text preview.
pub fn preview_docx(path: &Path) -> Result<String, String> {
    let mut archive = open_package(path)?;

    // Word on the web names it document2.xml, so ask the package.
    let links = read_zip_entry_string(&mut archive, "_rels/.rels").unwrap_or_default();
    let main = elements(&links, "Relationship")
        .iter()
        .filter(|l| {
            l.attribute("Type")
                .is_some_and(|t| t.ends_with("/officeDocument"))
        })
        .find_map(|l| l.attribute("Target"))
        .map_or("word/document.xml", |t| t.trim_start_matches('/'));
    let xml = read_zip_entry_string(&mut archive, main)
        .ok_or_else(|| "无法读取 Word 文档内容".to_string())?;

    let mut text = body_text(&xml, MAX_CHARS);
    if text.is_empty() {
        text.push_str("（无文本内容）");
    }
    Ok(format!("📝 Word 文档\n\n{}", text.trim_end()))
}

/// Those of the shared strings, one per `<si>`, that a sheet asks for by their
/// position, where empty ones count. They stand in the order in which they
/// were first typed anywhere in the workbook, so the first rows of a sheet can
/// need the last ones: read until all are found, but keep only those.
fn shared_strings(xml: impl Read, wanted: &HashSet<usize>) -> HashMap<usize, String> {
    const CHUNK: u64 = 1024 * 1024;
    let mut xml = xml.take(MAX_STRINGS_BYTES);
    let mut found = HashMap::new();
    let mut buf = Vec::new();
    let mut position = 0;
    while found.len() < wanted.len() {
        let more = xml.by_ref().take(CHUNK).read_to_end(&mut buf);
        if !matches!(more, Ok(n) if n > 0) {
            break;
        }
        // Up to the last `</si>`, which may have a prefix.
        let mut tags = (0..buf.len()).rev().filter(|&at| buf[at] == b'<');
        let end = tags.find_map(|at| {
            let name = buf[at..].strip_prefix(b"</")?;
            let len = name.iter().position(|&b| b == b'>')?;
            (name[..len].rsplit(|&b| b == b':').next() == Some(b"si")).then_some(at + len + 3)
        });
        let Some(end) = end else {
            // A cell holds 32767 characters at most.
            if buf.len() as u64 > 4 * CHUNK {
                break;
            }
            continue;
        };
        let part = String::from_utf8_lossy(&buf[..end]);
        for si in elements(&part, "si") {
            if wanted.contains(&position) {
                found.insert(position, cell_text(si.inner));
            }
            position += 1;
        }
        buf.drain(..end);
    }
    found
}

/// The `<t>` runs of a string joined, without the reading aids (`<rPh>`) that
/// Excel keeps next to Chinese and Japanese text.
fn cell_text(xml: &str) -> String {
    let mut parts = xml.split("<rPh");
    let first = parts.next().unwrap_or_default();
    std::iter::once(first)
        .chain(parts.filter_map(|p| p.split_once("</rPh>").map(|(_, rest)| rest)))
        .flat_map(|part| extract_tag_texts(part, "t"))
        .collect()
}

/// Files keep up to 17 digits (0.30000000000000004); Excel shows 15 at most.
fn format_number(raw: &str) -> String {
    match raw.trim().parse::<f64>() {
        Ok(n) if n.is_finite() => format!("{n:.14e}")
            .parse::<f64>()
            .map_or_else(|_| raw.to_string(), |n| n.to_string()),
        _ => raw.to_string(),
    }
}

/// How a number is shown, as far as it changes what the number says.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct NumberFormat {
    date: bool,
    time: bool,
    seconds: bool,
    /// `[h]:mm`: hours that go on past 24.
    elapsed: bool,
    percent: bool,
}

impl NumberFormat {
    /// The formats Excel does not write out, by number. Dates and times differ
    /// by language; these are the Chinese ones where they do.
    fn built_in(id: u32) -> Self {
        Self::from_code(match id {
            9 | 10 => "0%",
            14..=17 | 27..=31 | 36 | 50..=54 | 57 | 58 => "yyyy/m/d",
            18 | 20 | 32 | 34 | 55 => "h:mm",
            19 | 21 | 33 | 35 | 45 | 47 | 56 => "h:mm:ss",
            22 => "yyyy/m/d h:mm",
            46 => "[h]:mm:ss",
            _ => "General",
        })
    }

    fn from_code(code: &str) -> Self {
        let mut format = Self::default();
        // Only the part for positive numbers.
        let code = code.to_lowercase();
        let mut chars = code.chars();
        while let Some(c) = chars.next() {
            match c {
                ';' => break,
                '"' => {
                    chars.by_ref().find(|&c| c == '"');
                }
                '\\' | '_' | '*' => {
                    chars.next();
                }
                '[' => {
                    let inner: String = chars.by_ref().take_while(|&c| c != ']').collect();
                    let unit = inner.trim_matches(['h', 'm', 's']).is_empty();
                    if unit && !inner.is_empty() {
                        format.time = true;
                        format.elapsed = true;
                    }
                }
                'y' | 'd' => format.date = true,
                'h' => format.time = true,
                's' => (format.time, format.seconds) = (true, true),
                '%' => format.percent = true,
                _ => {}
            }
        }
        format
    }

    fn show(self, raw: &str, date_1904: bool) -> String {
        let number = raw.trim().parse::<f64>().ok().filter(|n| n.is_finite());
        let Some(number) = number else {
            return raw.to_string();
        };
        if self.percent {
            return format_number(&(number * 100.0).to_string()) + "%";
        }
        // Excel shows no dates before 1900 or after 9999.
        if !(self.date || self.time) || !(0.0..2_958_466.0).contains(&number) {
            return format_number(raw);
        }
        let seconds = (number * 86400.0).round() as i64;
        let (days, seconds) = (seconds / 86400, seconds % 86400);
        let mut parts = Vec::new();
        if self.date {
            let (y, m, d) = date_of(days, date_1904);
            parts.push(format!("{y}/{m}/{d}"));
        }
        if self.time {
            let hours = seconds / 3600 + if self.elapsed { days * 24 } else { 0 };
            let mut time = format!("{hours}:{:02}", seconds / 60 % 60);
            if self.seconds {
                time += &format!(":{:02}", seconds % 60);
            }
            parts.push(time);
        }
        parts.join(" ")
    }
}

/// Excel's day 1 is January 1, 1900 (or day 0 January 1, 1904). It takes 1900
/// for a leap year, so that from March on it is one day ahead.
fn date_of(day: i64, date_1904: bool) -> (i64, i64, i64) {
    let day = match (date_1904, day) {
        (true, _) => day + 1462,
        (false, ..=59) => day + 1,
        (false, _) => day,
    };
    // Days since March 1 of year 0; years then end with the leap day.
    let z = day + 693_899;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, doy - (153 * mp + 2) / 5 + 1)
}

/// The number format of every cell style, by the style's number.
fn cell_formats(styles: &str) -> Vec<NumberFormat> {
    let own: HashMap<_, _> = elements(styles, "numFmt")
        .iter()
        .filter_map(|f| {
            let code = decode_xml_entities(f.attribute("formatCode")?);
            Some((f.attribute("numFmtId")?, NumberFormat::from_code(&code)))
        })
        .collect();
    let formats = elements(styles, "cellXfs");
    let formats = formats.first().map_or("", |f| f.inner);
    elements(formats, "xf")
        .iter()
        .map(|xf| {
            let id = xf.attribute("numFmtId").unwrap_or("0");
            own.get(id)
                .copied()
                .unwrap_or_else(|| NumberFormat::built_in(id.parse().unwrap_or(0)))
        })
        .collect()
}

/// What the cells of a sheet refer to.
#[derive(Default)]
struct Workbook {
    shared: HashMap<usize, String>,
    formats: Vec<NumberFormat>,
    date_1904: bool,
}

/// Which of the shared strings a cell shows, if any.
fn shared_index(cell: &Element) -> Option<usize> {
    if cell.attribute("t") != Some("s") {
        return None;
    }
    extract_tag_texts(cell.inner, "v").concat().parse().ok()
}

/// What a `<c>` element holds. Only `t="s"` refers to the shared strings;
/// without a type it is a number.
fn cell_value(cell: &Element, book: &Workbook) -> String {
    let value = extract_tag_texts(cell.inner, "v").concat();
    match cell.attribute("t") {
        Some("s") => shared_index(cell)
            .and_then(|i| book.shared.get(&i))
            .map_or_else(|| "…".to_string(), Clone::clone),
        Some("inlineStr") => cell_text(cell.inner),
        Some("b") => if value == "1" { "TRUE" } else { "FALSE" }.to_string(),
        None | Some("n") if !value.is_empty() => {
            let style = cell.attribute("s").and_then(|s| s.parse::<usize>().ok());
            let format = style.and_then(|s| book.formats.get(s));
            format
                .copied()
                .unwrap_or_default()
                .show(&value, book.date_1904)
        }
        _ => value,
    }
}

/// Zero-based column of a cell reference such as "AB12".
fn column_of(reference: &str) -> Option<usize> {
    let letters = reference.bytes().take_while(u8::is_ascii_uppercase);
    letters
        .fold(0usize, |n, b| {
            n.saturating_mul(26) + usize::from(b - b'A') + 1
        })
        .checked_sub(1)
}

/// The top left of a sheet: the cells of its first rows that are not empty,
/// with their columns.
fn top_left(xml: &str) -> Vec<Vec<(usize, Element<'_>)>> {
    elements(xml, "row")
        .iter()
        .map(|row| {
            let cells = elements(row.inner, "c").into_iter().enumerate();
            cells
                .map(|(i, cell)| (cell.attribute("r").and_then(column_of).unwrap_or(i), cell))
                .take_while(|(column, _)| *column < MAX_COLUMNS)
                .filter(|(_, cell)| !cell.inner.is_empty())
                .collect::<Vec<_>>()
        })
        .filter(|cells| !cells.is_empty())
        .take(MAX_ROWS + 1)
        .collect()
}

/// One line per row, cells kept in their columns.
fn sheet_text(rows: &[Vec<(usize, Element)>], book: &Workbook) -> String {
    let mut lines = Vec::new();
    for row in rows.iter().take(MAX_ROWS) {
        let mut cells: Vec<String> = Vec::new();
        for (column, cell) in row {
            cells.resize(cells.len().max(column + 1), String::new());
            // A line break inside a cell would look like a new row. Excel
            // writes the first half of a Windows one as "_x000D_".
            let value = cell_value(cell, book).replace("_x000D_", "");
            cells[*column] = value.replace(['\r', '\n'], " ");
        }
        if cells.iter().any(|c| !c.trim().is_empty()) {
            lines.push(cells.join("\t").trim_end().to_string());
        }
    }
    if rows.len() > MAX_ROWS {
        lines.push("…".to_string());
    }
    lines.join("\n")
}

/// XLSX: the top left of the first sheet that has anything in it.
pub fn preview_xlsx(path: &Path) -> Result<String, String> {
    let mut archive = open_package(path)?;

    let mut entry = |name: &str| read_zip_entry_string(&mut archive, name).unwrap_or_default();
    let workbook = entry("xl/workbook.xml");
    let mut book = Workbook {
        date_1904: elements(&workbook, "workbookPr")
            .iter()
            .any(|p| matches!(p.attribute("date1904"), Some("1" | "true"))),
        ..Default::default()
    };
    let styles = read_zip_entry_start(&mut archive, "xl/styles.xml", MAX_STYLES_BYTES);
    book.formats = cell_formats(&styles.unwrap_or_default());

    let mut sheets = parts_in_order(&mut archive, "xl", "workbook.xml", "sheet");
    if sheets.is_empty() {
        let mut names = archive.file_names();
        let first = names.find(|n| n.starts_with("xl/worksheets/sheet") && n.ends_with(".xml"));
        sheets.extend(first.map(str::to_string));
    }
    if sheets.is_empty() {
        return Ok("📊 Excel · （未找到工作表）".to_string());
    }
    let mut text = String::new();
    // Not all of them: a workbook can have hundreds.
    for sheet in sheets.iter().take(5) {
        let sheet_xml = read_zip_entry_string(&mut archive, sheet).unwrap_or_default();
        let rows = top_left(&sheet_xml);
        let cells = rows.iter().flatten();
        let wanted = cells.filter_map(|(_, cell)| shared_index(cell)).collect();
        if let Ok(strings) = archive.by_name("xl/sharedStrings.xml") {
            book.shared = shared_strings(strings, &wanted);
        }
        text = sheet_text(&rows, &book);
        if !text.is_empty() {
            break;
        }
    }
    if text.is_empty() {
        text.push_str("（没有内容）");
    }
    Ok(sheet_preview(&text))
}

fn sheet_preview(text: &str) -> String {
    first_chars(format!("📊 Excel 工作表预览\n\n{text}"))
}

fn first_chars(mut out: String) -> String {
    if let Some((end, _)) = out.char_indices().nth(MAX_CHARS) {
        out.truncate(end);
        out.push_str("\n…");
    }
    out.trim_end().to_string()
}

/// What web systems export under the name of an Excel or Word file: a web
/// page, the XML of Office 2003, or for sheets lines of cells between tabs.
/// Office opens them all. None if it is something else.
pub fn preview_export(path: &Path, sheet: bool) -> Option<String> {
    let mut bytes = Vec::new();
    let file = std::fs::File::open(path).ok()?;
    file.take(MAX_ENTRY_BYTES).read_to_end(&mut bytes).ok()?;
    let text = super::decode_text(&bytes, bytes.len() as u64 == MAX_ENTRY_BYTES)?;
    let is_page = text.trim_start().starts_with('<');
    let mut lines = if is_page && text.contains("<w:p") {
        return Some(format!(
            "📝 Word 文档\n\n{}",
            body_text(&text, MAX_CHARS).trim_end()
        ));
    } else if is_page {
        page_lines(&text, sheet)
    } else if sheet && text.lines().next()?.contains('\t') {
        text.lines()
            .take(MAX_ROWS + 1)
            .map(str::to_string)
            .collect()
    } else {
        return None;
    };
    if lines.is_empty() {
        return None;
    }
    if lines.len() > MAX_ROWS {
        lines.truncate(MAX_ROWS);
        lines.push("…".to_string());
    }
    let lines = lines.join("\n");
    Some(if sheet {
        sheet_preview(&lines)
    } else {
        first_chars(format!("📝 Word 文档\n\n{lines}"))
    })
}

/// The first lines of a web page: paragraphs, and the rows of tables with
/// their cells in their columns. For a sheet, only the rows.
fn page_lines(page: &str, sheet: bool) -> Vec<String> {
    // The ends of the last cell, row and table can be missing.
    let page = &(page.to_string() + "</table>");
    let mut lines = Vec::new();
    let mut text = String::new();
    let mut row: Option<Vec<String>> = None;
    // How many more rows a cell from above reaches down in each column.
    let mut reach: Vec<usize> = Vec::new();
    // Columns that the open cell takes up beside its first.
    let mut wide = 0;
    let mut in_cell = false;
    let mut i = 0;
    while lines.len() <= MAX_ROWS {
        let tag = page[i..].find('<').map(|n| i + n);
        push_words(&mut text, &page[i..tag.unwrap_or(page.len())]);
        let Some(tag) = tag else { break };
        if page[tag..].starts_with("<!--") {
            let Some(end) = page[tag..].find("-->") else {
                break;
            };
            i = tag + end + 3;
            continue;
        }
        let Some(end) = page[tag..].find('>').map(|n| tag + n) else {
            break;
        };
        i = end + 1;
        let inside = &page[tag + 1..end];
        let closing = inside.starts_with('/');
        let inside = inside.trim_matches('/');
        let name_end = inside
            .find(|c: char| c.is_whitespace())
            .unwrap_or(inside.len());
        let (name, attributes) = inside.split_at(name_end);
        let name = name
            .rsplit(':')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let number = |attribute: &str| {
            let attributes = attributes.to_ascii_lowercase();
            let value = attributes.split_once(attribute)?.1.strip_prefix('=')?;
            let value = value.trim_start_matches(['"', '\'']);
            let end = value.find(|c: char| !c.is_ascii_digit());
            value[..end.unwrap_or(value.len())].parse::<usize>().ok()
        };
        match name.as_str() {
            "style" | "script" | "title" | "xml" if !closing && !page[..end].ends_with('/') => {
                let close = page[i..].match_indices("</").find(|(at, _)| {
                    let rest = &page.as_bytes()[i + at + 2..];
                    rest.get(..name.len())
                        .is_some_and(|n| n.eq_ignore_ascii_case(name.as_bytes()))
                });
                let Some((at, _)) = close else { break };
                i += at;
            }
            "td" | "th" | "cell" | "tr" | "row" | "table" => {
                if let Some(cells) = row.as_mut().filter(|_| in_cell) {
                    cells.push(std::mem::take(&mut text).trim_end().to_string());
                    cells.resize(cells.len() + wide, String::new());
                    (in_cell, wide) = (false, 0);
                }
                let is_cell = matches!(name.as_str(), "td" | "th" | "cell");
                if !is_cell {
                    // The end of a row can be left out.
                    if let Some(mut cells) = row.take() {
                        cells.truncate(MAX_COLUMNS);
                        let line = cells.join("\t");
                        if !line.trim().is_empty() {
                            lines.push(line.trim_end().to_string());
                        }
                        reach.iter_mut().for_each(|n| *n = n.saturating_sub(1));
                    } else if !sheet && !text.trim().is_empty() {
                        lines.push(std::mem::take(&mut text).trim_end().to_string());
                    }
                    text.clear();
                }
                match &mut row {
                    _ if closing => {}
                    None if !is_cell && name != "table" => row = Some(Vec::new()),
                    // Further ones are not shown. Without an end they would make
                    // a page of many short rows take minutes.
                    Some(cells) if is_cell && cells.len() < MAX_COLUMNS => {
                        // Office 2003 passes over empty cells and counts from 1.
                        let at = number("index").unwrap_or(0).min(MAX_COLUMNS);
                        cells.resize(cells.len().max(at.saturating_sub(1)), String::new());
                        while reach.get(cells.len()).is_some_and(|&n| n > 0) {
                            cells.push(String::new());
                        }
                        in_cell = true;
                        wide = number("colspan").map_or(0, |n| n.saturating_sub(1));
                        wide = number("mergeacross").unwrap_or(wide).min(MAX_COLUMNS);
                        let down = number("rowspan").unwrap_or(1);
                        let columns = cells.len()..=cells.len() + wide;
                        reach.resize(reach.len().max(columns.end() + 1), 0);
                        // This row counts too, and is taken off at its end.
                        reach[columns].fill(down);
                        text.clear();
                    }
                    _ => {}
                }
            }
            "p" | "br" | "div" | "li" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                if row.is_some() {
                    push_words(&mut text, " ");
                } else {
                    if !sheet && !text.trim().is_empty() {
                        lines.push(text.trim_end().to_string());
                    }
                    text.clear();
                }
            }
            _ => {}
        }
    }
    if !sheet && !text.trim().is_empty() {
        lines.push(text.trim_end().to_string());
    }
    lines
}

/// Text of a web page, where any blanks and line breaks count as one blank.
fn push_words(text: &mut String, source: &str) {
    let source = source.replace("&nbsp;", " ").replace("&ldquo;", "“");
    let source = source.replace("&rdquo;", "”").replace("&mdash;", "—");
    for c in decode_xml_entities(&source).chars() {
        if !c.is_whitespace() {
            text.push(c);
        } else if !text.is_empty() && !text.ends_with(' ') {
            text.push(' ');
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_a_t_runs() {
        let xml = r#"<p><a:t>Hello</a:t><a:t xml:space="preserve"> World</a:t></p>"#;
        let texts = extract_tag_texts(xml, "t");
        assert_eq!(texts, vec!["Hello", " World"]);
    }

    #[test]
    fn extract_w_t_with_entities() {
        let xml = r#"<w:t>A &amp; B &lt;C&gt;</w:t>"#;
        let texts = extract_tag_texts(xml, "t");
        assert_eq!(texts, vec!["A & B <C>"]);
    }

    #[test]
    fn entities_are_decoded_once() {
        assert_eq!(decode_xml_entities("&amp;lt; &lt; &amp;"), "&lt; < &");
    }

    #[test]
    fn a_document_that_cannot_be_read_says_why() {
        let path = std::env::temp_dir().join(format!("fz-{}-why.docx", std::process::id()));
        for (bytes, why) in [
            (&b""[..], "文件是空的"),
            (
                b"PK\x03\x04 the rest is still to come",
                "文件不完整，或不是这种格式",
            ),
        ] {
            std::fs::write(&path, bytes).unwrap();
            assert_eq!(preview_docx(&path).unwrap_err(), why);
        }
        std::fs::remove_file(&path).unwrap();
        assert_eq!(preview_docx(&path).unwrap_err(), super::super::GONE);
    }

    /// The container of the old formats with entries of these names.
    fn old_container(names: &[&str]) -> Vec<u8> {
        let mut file = OLD_OFFICE.to_vec();
        file.resize(512, 0);
        file[30] = 9;
        file[48] = 1;
        file.resize(1024, 0xFF);
        for name in names {
            let mut entry: Vec<_> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
            entry.resize(128, 0);
            file.extend(entry);
        }
        file
    }

    #[test]
    fn renamed_old_documents_are_not_said_to_have_a_password() {
        let path = std::env::temp_dir().join(format!("fz-{}-old.docx", std::process::id()));
        for (names, why) in [
            (["Root Entry", "WordDocument"], "旧版 Office"),
            (["Root Entry", "Workbook"], "旧版 Office"),
            (["Root Entry", "EncryptedPackage"], "密码"),
        ] {
            std::fs::write(&path, old_container(&names)).unwrap();
            let error = preview_docx(&path).unwrap_err();
            assert!(error.contains(why), "{names:?}: {error}");
        }
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn exported_pages_show_their_table() {
        let page = r#"<html><head><style><!-- td{} --></style><title>报表</title></head><body>
<!--[if gte mso 9]><xml><tr><td>no</td></tr></xml><![endif]-->标题
<TABLE><TR><TD COLSPAN=2>2026&#24180;</TD><th colspan="2">合计</th><td>x</td></TR>
<tr><td rowspan="2">华东</td><td>上海<br/>浦东</td><td>1 &lt;
 2&nbsp;元</td></tr>
<tr><td>杭州</td><td><font color=red>30%</font></td></tr>
<tr><td></td></tr>
<tr><td>华南<td>深圳"#;
        let rows = page_lines(page, true);
        assert_eq!(
            rows,
            [
                "2026年\t\t合计\t\tx",
                "华东\t上海 浦东\t1 < 2 元",
                "\t杭州\t30%",
                "华南\t深圳"
            ]
        );
        // A document keeps what is outside of tables.
        let lines = page_lines(page, false);
        assert_eq!(lines[..2], ["标题", "2026年\t\t合计\t\tx"]);

        let xml = r#"<?xml version="1.0"?><Workbook><Author>a</Author><Styles><Style ss:ID="s1"/></Styles><Worksheet><Table>
<Row><Cell><Data ss:Type="String">员工</Data></Cell><Cell ss:Index="3"><Data ss:Type="Number">5</Data></Cell></Row>
<Row/></Table></Worksheet></Workbook>"#;
        assert_eq!(page_lines(xml, true), ["员工\t\t5"]);
    }

    #[test]
    fn a_page_with_endless_columns_does_not_take_minutes() {
        let wide = "<td rowspan=999999 colspan=99>".repeat(30_000);
        let page = format!("<tr>{wide}{}<tr><td>end", "<tr><td>".repeat(100_000));
        let start = std::time::Instant::now();
        assert!(page_lines(&page, true).is_empty());
        assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
    }

    #[test]
    fn half_a_presentation_is_said_to_be_incomplete_without_reading_all_of_it() {
        let path = std::env::temp_dir().join(format!("fz-{}-half.pptx", std::process::id()));
        let file = std::fs::File::create(&path).unwrap();
        // Sparse. Looking through all of it takes seconds.
        file.set_len(3 << 30).unwrap();
        let start = std::time::Instant::now();
        let error = preview_pptx(&path).unwrap_err();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(error, INCOMPLETE);
        assert!(start.elapsed().as_millis() < 500, "{:?}", start.elapsed());
    }

    fn zip_file(name: &str, entries: &[(&str, &str)]) -> std::path::PathBuf {
        use std::io::Write;
        let path = std::env::temp_dir().join(format!("fz-{name}-{}", std::process::id()));
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        for (entry, xml) in entries {
            let options = zip::write::SimpleFileOptions::default();
            zip.start_file(*entry, options).unwrap();
            zip.write_all(xml.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        path
    }

    #[test]
    fn xlsx_shows_the_first_visible_sheet_with_dates_and_percentages() {
        let path = zip_file(
            "dates.xlsx",
            &[
                (
                    "xl/worksheets/sheet1.xml",
                    "<worksheet><sheetData><row><c><v>1</v></c></row></sheetData></worksheet>",
                ),
                (
                    "xl/worksheets/sheet2.xml",
                    r#"<worksheet><sheetData>
<row r="1"><c r="A1" s="1"><v>45730</v></c><c r="B1" s="2"><v>45730.604166666664</v></c><c r="C1" s="3"><v>0.125</v></c><c r="D1" s="4"><v>1.5</v></c></row>
<row r="2"><c r="A2" s="0"><v>45730</v></c><c r="B2" s="5"><v>1234.5</v></c><c r="C2" s="1"><v>1</v></c><c r="D2" s="1"><v>-3</v></c></row>
</sheetData></worksheet>"#,
                ),
                (
                    "xl/workbook.xml",
                    r#"<workbook><workbookPr defaultThemeVersion="1"/><sheets><sheet name="old" sheetId="1" state="hidden" r:id="rId1"/><sheet name="销售 r" sheetId="3" r:id="rId2"/><sheet name="x" sheetId="2" r:id="rId1"/></sheets></workbook>"#,
                ),
                (
                    "xl/_rels/workbook.xml.rels",
                    r#"<Relationships><Relationship Id="rId1" Type="t" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="t" Target="/xl/worksheets/sheet2.xml"/></Relationships>"#,
                ),
                (
                    "xl/styles.xml",
                    r#"<styleSheet><numFmts count="3"><numFmt numFmtId="176" formatCode="yyyy&quot;年&quot;m&quot;月&quot;d&quot;日&quot;\ h:mm;@"/><numFmt numFmtId="177" formatCode="[$-804][h]:mm"/><numFmt numFmtId="178" formatCode="[Red]&quot;day &quot;#,##0.00"/></numFmts><cellStyleXfs count="1"><xf numFmtId="14"/></cellStyleXfs><cellXfs count="6"><xf numFmtId="0"/><xf numFmtId="14" applyNumberFormat="1"><alignment/></xf><xf numFmtId="176"/><xf numFmtId="10"/><xf numFmtId="177"/><xf numFmtId="178"/></cellXfs></styleSheet>"#,
                ),
            ],
        );
        let text = preview_xlsx(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        assert_eq!(
            text.lines().skip(2).collect::<Vec<_>>(),
            [
                "2025/3/14\t2025/3/14 14:30\t12.5%\t36:00",
                "45730\t1234.5\t1900/1/1\t-3"
            ]
        );
    }

    #[test]
    fn excel_days() {
        for (day, date) in [
            (59, (1900, 2, 28)),
            (61, (1900, 3, 1)),
            (36585, (2000, 2, 29)),
            (45657, (2024, 12, 31)),
            (45658, (2025, 1, 1)),
        ] {
            assert_eq!(date_of(day, false), date, "{day}");
        }
        assert_eq!(date_of(0, true), (1904, 1, 1));
    }

    #[test]
    fn slides_come_in_the_order_of_the_presentation() {
        let slide = |text: &str| format!("<p:sld><a:p><a:t>{text}</a:t></a:p></p:sld>");
        let (made_first, made_second) = (slide("结尾"), slide("开头"));
        let path = zip_file(
            "order.pptx",
            &[
                ("ppt/slides/slide1.xml", &made_first),
                ("ppt/slides/slide2.xml", &made_second),
                (
                    "ppt/presentation.xml",
                    r#"<p:presentation><p:sldIdLst><p:sldId id="257" r:id="rId3"/><p:sldId id="256" r:id="rId2"/></p:sldIdLst></p:presentation>"#,
                ),
                (
                    "ppt/_rels/presentation.xml.rels",
                    r#"<Relationships><Relationship Target="slides/slide1.xml" Id="rId2"/><Relationship Target="slides/slide2.xml" Id="rId3"/></Relationships>"#,
                ),
            ],
        );
        let text = preview_pptx(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        assert!(
            text.find("开头").unwrap() < text.find("结尾").unwrap(),
            "{text}"
        );
    }

    #[test]
    fn word_tables_tabs_and_line_breaks_stay_apart() {
        let cell =
            |text: &str| format!("<w:tc><w:tcPr/><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:tc>");
        let row =
            |a: &str, b: &str, c: &str| format!("<w:tr>{}{}{}</w:tr>", cell(a), cell(b), cell(c));
        let xml = [
            r#"<w:p><w:pPr><w:tabs><w:tab w:val="left" w:pos="420"/></w:tabs></w:pPr>"#,
            "<w:r><w:t>甲方：</w:t><w:tab/><w:t>张三</w:t><w:br/><w:t>第二行</w:t></w:r></w:p>",
            r#"<w:p w:rsidR="1"/><w:tbl>"#,
            &row("姓名", "数量", "金额"),
            &row("", "3", ""),
            "<w:tr><w:tc><w:p><w:r><w:t>一</w:t></w:r></w:p><w:p><w:r><w:t>二</w:t></w:r></w:p></w:tc></w:tr>",
            "</w:tbl><w:p><w:r><w:t>A &amp;lt; B</w:t></w:r></w:p>",
        ]
        .concat();
        assert_eq!(
            body_text(&xml, 1000),
            "甲方：\t张三\n第二行\n姓名\t数量\t金额\n\t3\n一 二\nA &lt; B\n"
        );
    }

    #[test]
    fn word_text_boxes_are_shown_once() {
        let text = |t: &str| format!("<w:p><w:r><w:t>{t}</w:t></w:r></w:p>");
        // The copy for old programs can hold another box with its own copy.
        let nested = format!("<mc:Fallback>{}</mc:Fallback>", text("旧"));
        let xml = format!(
            "<w:p><w:r><w:t>前</w:t></w:r><w:r><mc:AlternateContent><mc:Choice>{}</mc:Choice>\
<mc:Fallback><v:textbox>{nested}{}</v:textbox></mc:Fallback></mc:AlternateContent></w:r>\
<w:r><w:t>后</w:t></w:r></w:p>",
            text("框"),
            text("旧")
        );
        assert_eq!(body_text(&xml, 1000), "前\n框\n后\n");
    }

    #[test]
    fn long_and_cut_off_text_ends() {
        let xml = "<w:p><w:t>一二三四</w:t></w:p>".repeat(100);
        assert_eq!(body_text(&xml, 30), "一二三四\n一二三四\n一二三四\n…\n");
        for end in 0..xml.len().min(60) {
            if xml.is_char_boundary(end) {
                body_text(&xml[..end], 1000);
            }
        }
    }

    #[test]
    fn word_text_can_have_another_file_name() {
        let path = zip_file(
            "online.docx",
            &[
                (
                    "_rels/.rels",
                    r#"<Relationships><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document2.xml"/></Relationships>"#,
                ),
                ("word/document2.xml", "<w:p><w:t>正文</w:t></w:p>"),
            ],
        );
        let text = preview_docx(&path);
        // A password turns the file into another kind of container.
        std::fs::write(&path, b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1").unwrap();
        let locked = preview_docx(&path);
        std::fs::remove_file(path).unwrap();
        assert_eq!(text.unwrap(), "📝 Word 文档\n\n正文");
        assert!(locked.unwrap_err().contains("密码"));
    }

    /// A workbook as Excel writes it: 张三 3, 李四 1, with formatted, empty and
    /// annotated shared strings before the ones the rows use.
    fn workbook(name: &str, sheet_data: &str) -> std::path::PathBuf {
        use std::io::Write;
        const STRINGS: &str = r#"<sst count="6"><si><t>姓名</t></si><si><r><t>数</t></r><r><rPr><b/></rPr><t>量</t></r></si><si><t/></si><si><t>张三</t><rPh sb="0" eb="1"><t>ZHANG</t></rPh></si><si/><si><t xml:space="preserve">李四 </t></si></sst>"#;
        let path = std::env::temp_dir().join(format!("fz-{name}-{}.xlsx", std::process::id()));
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        for (entry, xml) in [
            ("xl/sharedStrings.xml", STRINGS.to_string()),
            (
                "xl/worksheets/sheet1.xml",
                format!("<worksheet><sheetData>{sheet_data}</sheetData></worksheet>"),
            ),
        ] {
            zip.start_file(entry, options).unwrap();
            zip.write_all(xml.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        path
    }

    fn rows(name: &str, sheet_data: &str) -> Vec<String> {
        let path = workbook(name, sheet_data);
        let text = preview_xlsx(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        text.lines().skip(2).map(str::to_string).collect()
    }

    #[test]
    fn xlsx_numbers_stay_numbers_and_strings_keep_their_place() {
        let data = r#"<row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c></row>
<row r="2"><c r="A2" t="s"><v>3</v></c><c r="B2"><v>3</v></c></row>
<row r="3"><c r="A3" t="s"><v>5</v></c><c r="B3" s="4"><v>1</v></c></row>"#;
        assert_eq!(rows("numbers", data), ["姓名\t数量", "张三\t3", "李四 \t1"]);
    }

    #[test]
    fn numeric_character_references_are_text() {
        // As openpyxl writes 姓名 and é.
        assert_eq!(
            decode_xml_entities("&#22995;&#x540D; &#233;&#10;&amp;#65;"),
            "姓名 é\n&#65;"
        );
        for as_it_is in ["R&D", "&", "&;", "&#;", "&#xD800;", "&名;", "a&nbsp;b"] {
            assert_eq!(decode_xml_entities(as_it_is), as_it_is);
        }
    }

    #[test]
    fn shared_strings_far_down_are_found() {
        // More than one chunk; every third one is empty, and one looks like XML.
        let mut xml = String::from(r#"<x:sst xmlns:x="m">"#);
        for i in 0..60_000 {
            xml += &match i % 3 {
                0 => "<x:si/>".to_string(),
                1 => format!("<x:si><x:t>一只 si> &lt;/si> {i}</x:t></x:si>"),
                _ => format!("<x:si><x:r><x:t>行</x:t></x:r><x:r><x:t>{i}</x:t></x:r></x:si>"),
            };
        }
        xml += "</x:sst>";
        assert!(xml.len() > 2 * 1024 * 1024);
        let wanted = HashSet::from([2, 3, 30_001, 59_999, 70_000]);
        let found = shared_strings(xml.as_bytes(), &wanted);
        let expected = [
            (2, "行2"),
            (3, ""),
            (30_001, "一只 si> </si> 30001"),
            (59_999, "行59999"),
        ];
        let expected = expected.map(|(i, text)| (i, text.to_string()));
        assert_eq!(found, HashMap::from(expected));
    }

    #[test]
    fn shared_strings_without_an_end_are_given_up() {
        struct Endless(u64);
        impl Read for Endless {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                buf.fill(b'x');
                self.0 += buf.len() as u64;
                assert!(self.0 <= 2 * MAX_STRINGS_BYTES, "reads on and on");
                Ok(buf.len())
            }
        }
        assert!(shared_strings(Endless(0), &HashSet::from([0])).is_empty());
        let many = "&".repeat(1024 * 1024);
        assert_eq!(decode_xml_entities(&many), many);
    }

    #[test]
    fn xlsx_formats_after_a_long_list_of_styles() {
        let fills = "<fill><patternFill patternType=\"solid\"/></fill>".repeat(50_000);
        let styles = format!(
            r#"<styleSheet><fills>{fills}</fills><cellXfs><xf numFmtId="0"/><xf numFmtId="14"/></cellXfs></styleSheet>"#
        );
        assert!(styles.len() as u64 > MAX_ENTRY_BYTES);
        let row = r#"<row><c s="1"><v>45730</v></c></row>"#;
        let path = zip_file(
            "styles.xlsx",
            &[
                ("xl/styles.xml", &styles),
                ("xl/worksheets/sheet1.xml", row),
            ],
        );
        let text = preview_xlsx(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        assert!(text.ends_with("\n2025/3/14"), "{text}");
    }

    #[test]
    fn xlsx_passes_over_empty_sheets() {
        let path = zip_file(
            "empty.xlsx",
            &[
                (
                    "xl/workbook.xml",
                    r#"<workbook><sheets><sheet r:id="rId1"/><sheet r:id="rId2"/></sheets></workbook>"#,
                ),
                (
                    "xl/_rels/workbook.xml.rels",
                    r#"<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Target="worksheets/sheet2.xml"/></Relationships>"#,
                ),
                (
                    "xl/worksheets/sheet1.xml",
                    "<worksheet><sheetData/></worksheet>",
                ),
                (
                    "xl/worksheets/sheet2.xml",
                    r#"<worksheet><sheetData><row r="1"/><row r="2"><c r="A2" s="1"/></row><row r="3"><c r="B3"><v>7</v></c></row></sheetData></worksheet>"#,
                ),
            ],
        );
        let text = preview_xlsx(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        assert!(text.ends_with("\n\t7"), "{text}");
    }

    #[test]
    fn xlsx_cell_types_gaps_and_float_noise() {
        let data = r#"<row r="1"><c r="A1"><v>0.30000000000000004</v></c><c r="C1" t="b"><v>1</v></c><c r="D1" t="str"><f>"a"</f><v>a&amp;b</v></c><c r="E1" t="inlineStr"><is><t>行内_x000D_
文字</t></is></c><c r="F1" t="e"><v>#DIV/0!</v></c></row>
<row r="2" spans="1:3"/><row r="3"><c r="A3" s="1"/></row>
<row r="4"><c r="B4"><v>1.5E-3</v></c><c r="C4" t="s"><v>99</v></c><c r="XFD4"><v>7</v></c></row>"#;
        assert_eq!(
            rows("types", data),
            ["0.3\t\tTRUE\ta&b\t行内 文字\t#DIV/0!", "\t0.0015\t…"]
        );
    }

    #[test]
    fn xlsx_shows_the_first_rows_of_a_long_sheet() {
        let data: String = (1..=100)
            .map(|i| format!(r#"<row r="{i}"><c r="A{i}"><v>{i}</v></c></row>"#))
            .collect();
        let rows = rows("long", &data);
        assert_eq!(rows.len(), MAX_ROWS + 1);
        assert_eq!((rows[39].as_str(), rows[40].as_str()), ("40", "…"));
    }

    #[test]
    fn preview_minimal_pptx_if_present() {
        // Optional fixture generated by scratch tooling; skip when absent.
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("scratch")
            .join("test_preview.pptx");
        if !path.exists() {
            return;
        }
        let text = preview_pptx(&path).expect("pptx preview");
        assert!(text.contains("Hello PPTX Preview"), "got: {}", text);
        assert!(text.contains("中文幻灯片预览测试"), "got: {}", text);
        assert!(text.contains("第 1 页"), "got: {}", text);
    }
}
