//! Lightweight text extraction for Office Open XML packages (PPTX / DOCX / XLSX).
//! These formats are ZIP archives; we only read the relevant XML parts.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek};
use std::path::Path;
use zip::ZipArchive;

const MAX_OFFICE_SIZE: u64 = 80 * 1024 * 1024;
const MAX_SLIDES: usize = 12;
const MAX_CHARS: usize = 6000;
const MAX_ROWS: usize = 40;
const MAX_COLUMNS: usize = 12;
const MAX_ENTRY_BYTES: u64 = 2 * 1024 * 1024;
/// Styles come before the text that needs them, and old workbooks that were
/// copied from others for years have a lot of them.
const MAX_STYLES_BYTES: u64 = 16 * 1024 * 1024;

/// Decode XML character references. Files made with Python (openpyxl, pandas)
/// write every Chinese character as one: "&#22995;".
fn decode_xml_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest.find(';').unwrap_or(0);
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
    let meta = std::fs::metadata(path).map_err(|e| format!("无法读取元数据: {}", e))?;
    if meta.len() > MAX_OFFICE_SIZE {
        return Err("PPTX 文件过大，无法预览".to_string());
    }
    let file = std::fs::File::open(path).map_err(|e| format!("无法打开文件: {}", e))?;
    let mut archive = ZipArchive::new(file).map_err(|e| format!("不是有效的 PPTX 文件: {}", e))?;

    let slide_names = list_slide_names(&mut archive);
    if slide_names.is_empty() {
        return Ok("（未找到幻灯片内容）".to_string());
    }

    let total = slide_names.len();
    let mut out = String::new();
    out.push_str(&format!("📑 PowerPoint · 共 {} 页\n", total));

    for (idx, slide_name) in slide_names.iter().take(MAX_SLIDES).enumerate() {
        if out.len() >= MAX_CHARS {
            out.push_str("\n…");
            break;
        }
        let Some(xml) = read_zip_entry_string(&mut archive, slide_name) else {
            continue;
        };
        // Paragraphs are </a:p>; runs inside a paragraph are many <a:t> fragments.
        out.push_str(&format!("\n── 第 {} 页 ──\n", idx + 1));
        let mut wrote_any = false;
        for part in xml.split("</a:p>") {
            if out.len() >= MAX_CHARS {
                out.push_str("…\n");
                break;
            }
            let texts = extract_tag_texts(part, "t");
            if texts.is_empty() {
                continue;
            }
            let line = texts.join("");
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            wrote_any = true;
            out.push_str(line);
            out.push('\n');
        }
        if !wrote_any {
            // Fallback: dump all text runs if paragraph split failed
            let texts = extract_tag_texts(&xml, "t");
            if texts.is_empty() {
                out.push_str("（无文本内容）\n");
            } else {
                out.push_str(&texts.join(""));
                out.push('\n');
            }
        }
    }

    if total > MAX_SLIDES {
        out.push_str(&format!("\n… 另有 {} 页未显示", total - MAX_SLIDES));
    }

    Ok(out.trim_end().to_string())
}

/// DOCX body text preview.
pub fn preview_docx(path: &Path) -> Result<String, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("无法读取元数据: {}", e))?;
    if meta.len() > MAX_OFFICE_SIZE {
        return Err("DOCX 文件过大，无法预览".to_string());
    }
    let file = std::fs::File::open(path).map_err(|e| format!("无法打开文件: {}", e))?;
    let mut archive = ZipArchive::new(file).map_err(|e| format!("不是有效的 DOCX 文件: {}", e))?;

    let xml = read_zip_entry_string(&mut archive, "word/document.xml")
        .ok_or_else(|| "无法读取 Word 文档内容".to_string())?;

    let mut body = String::from("📝 Word 文档\n\n");
    for part in xml.split("</w:p>") {
        if body.len() >= MAX_CHARS {
            body.push_str("\n…");
            break;
        }
        let texts = extract_tag_texts(part, "t");
        if texts.is_empty() {
            continue;
        }
        let line = texts.join("");
        if line.trim().is_empty() {
            continue;
        }
        body.push_str(line.trim());
        body.push('\n');
    }

    if body.trim() == "📝 Word 文档" {
        body.push_str("（无文本内容）");
    }
    Ok(body.trim_end().to_string())
}

/// Those of the shared strings, one per `<si>`, that a sheet asks for by their
/// position, where empty ones count. They stand in the order in which they
/// were first typed anywhere in the workbook, so the first rows of a sheet can
/// need the last ones: read until all are found, but keep only those.
fn shared_strings(mut xml: impl Read, wanted: &HashSet<usize>) -> HashMap<usize, String> {
    const CHUNK: u64 = 1024 * 1024;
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
        let Some(end) = end else { continue };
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
    let meta = std::fs::metadata(path).map_err(|e| format!("无法读取元数据: {}", e))?;
    if meta.len() > MAX_OFFICE_SIZE {
        return Err("XLSX 文件过大，无法预览".to_string());
    }
    let file = std::fs::File::open(path).map_err(|e| format!("无法打开文件: {}", e))?;
    let mut archive = ZipArchive::new(file).map_err(|e| format!("不是有效的 XLSX 文件: {}", e))?;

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
    let mut out = format!("📊 Excel 工作表预览\n\n{text}");
    if let Some((end, _)) = out.char_indices().nth(MAX_CHARS) {
        out.truncate(end);
        out.push_str("\n…");
    }
    Ok(out.trim_end().to_string())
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
