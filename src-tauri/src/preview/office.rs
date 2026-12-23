//! Lightweight text extraction for Office Open XML packages (PPTX / DOCX / XLSX).
//! These formats are ZIP archives; we only read the relevant XML parts.

use std::io::{Read, Seek};
use std::path::Path;
use zip::ZipArchive;

const MAX_OFFICE_SIZE: u64 = 80 * 1024 * 1024;
const MAX_SLIDES: usize = 12;
const MAX_CHARS: usize = 6000;
const MAX_ROWS: usize = 40;
const MAX_COLUMNS: usize = 12;
const MAX_ENTRY_BYTES: u64 = 2 * 1024 * 1024;

/// Decode basic XML character entities found in OOXML text runs.
fn decode_xml_entities(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        // Last, or "&amp;lt;" (the text "&lt;") would be decoded twice.
        .replace("&amp;", "&")
}

fn strip_inner_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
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
    fn attribute(&self, name: &str) -> Option<&'a str> {
        self.attributes.split_whitespace().find_map(|pair| {
            pair.strip_prefix(name)?
                .strip_prefix('=')?
                .trim_end_matches('/')
                .strip_prefix(['"', '\''])?
                .strip_suffix(['"', '\''])
        })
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
    let file = archive.by_name(name).ok()?;
    let mut buf = Vec::new();
    file.take(MAX_ENTRY_BYTES).read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

fn list_slide_names<R: Read + Seek>(archive: &mut ZipArchive<R>) -> Vec<String> {
    let mut slides = Vec::new();
    for i in 0..archive.len() {
        let Ok(file) = archive.by_index(i) else {
            continue;
        };
        let name = file.name().replace('\\', "/");
        if name.starts_with("ppt/slides/slide") && name.ends_with(".xml") && !name.contains("_rels")
        {
            slides.push(name);
        }
    }
    slides.sort_by(|a, b| {
        let num = |s: &str| {
            s.trim_start_matches("ppt/slides/slide")
                .trim_end_matches(".xml")
                .parse::<u32>()
                .unwrap_or(0)
        };
        num(a).cmp(&num(b))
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

/// The shared strings, one per `<si>`: cells refer to them by position, so
/// empty ones count, and the runs of a partly formatted one belong together.
fn shared_strings(xml: &str) -> Vec<String> {
    elements(xml, "si")
        .iter()
        .map(|si| cell_text(si.inner))
        .collect()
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

/// What a `<c>` element holds. Only `t="s"` refers to the shared strings;
/// without a type it is a number.
fn cell_value(cell: &Element, shared: &[String]) -> String {
    let value = extract_tag_texts(cell.inner, "v").concat();
    match cell.attribute("t") {
        Some("s") => match value.parse::<usize>().ok().and_then(|i| shared.get(i)) {
            Some(text) => text.clone(),
            // Beyond the part of the strings that was read.
            None => "…".to_string(),
        },
        Some("inlineStr") => cell_text(cell.inner),
        Some("b") => if value == "1" { "TRUE" } else { "FALSE" }.to_string(),
        Some(_) => value,
        None if value.is_empty() => value,
        None => format_number(&value),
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

/// The top left of a sheet: one line per row, cells kept in their columns.
fn sheet_text(xml: &str, shared: &[String]) -> String {
    let mut lines = Vec::new();
    for row in elements(xml, "row") {
        let mut cells: Vec<String> = Vec::new();
        for (i, cell) in elements(row.inner, "c").iter().enumerate() {
            let column = cell.attribute("r").and_then(column_of).unwrap_or(i);
            if column >= MAX_COLUMNS {
                break;
            }
            cells.resize(cells.len().max(column + 1), String::new());
            // A line break inside a cell would look like a new row.
            cells[column] = cell_value(cell, shared).replace(['\r', '\n'], " ");
        }
        if cells.iter().all(|c| c.trim().is_empty()) {
            continue;
        }
        if lines.len() == MAX_ROWS {
            lines.push("…".to_string());
            break;
        }
        lines.push(cells.join("\t").trim_end().to_string());
    }
    lines.join("\n")
}

/// XLSX: the top left of the first sheet.
pub fn preview_xlsx(path: &Path) -> Result<String, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("无法读取元数据: {}", e))?;
    if meta.len() > MAX_OFFICE_SIZE {
        return Err("XLSX 文件过大，无法预览".to_string());
    }
    let file = std::fs::File::open(path).map_err(|e| format!("无法打开文件: {}", e))?;
    let mut archive = ZipArchive::new(file).map_err(|e| format!("不是有效的 XLSX 文件: {}", e))?;

    let shared = read_zip_entry_string(&mut archive, "xl/sharedStrings.xml").unwrap_or_default();
    let shared = shared_strings(&shared);

    let mut sheet_name = None;
    for i in 0..archive.len() {
        let Ok(f) = archive.by_index(i) else {
            continue;
        };
        let n = f.name().replace('\\', "/");
        if n.starts_with("xl/worksheets/sheet") && n.ends_with(".xml") {
            sheet_name = Some(n);
            break;
        }
    }
    let Some(sheet) = sheet_name else {
        return Ok("📊 Excel · （未找到工作表）".to_string());
    };
    let sheet_xml = read_zip_entry_string(&mut archive, &sheet).unwrap_or_default();
    let mut text = sheet_text(&sheet_xml, &shared);
    if text.is_empty() {
        text = shared[..shared.len().min(MAX_ROWS)].join("\n");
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
    fn xlsx_cell_types_gaps_and_float_noise() {
        let data = r#"<row r="1"><c r="A1"><v>0.30000000000000004</v></c><c r="C1" t="b"><v>1</v></c><c r="D1" t="str"><f>"a"</f><v>a&amp;b</v></c><c r="E1" t="inlineStr"><is><t>行内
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
