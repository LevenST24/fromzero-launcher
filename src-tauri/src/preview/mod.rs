//! Unified file preview pipeline.
//!
//! Flow: path → resolve → classify(ext) → strategy → FilePreview
//! Strategies never dump multi-MB binaries over IPC; media uses the asset protocol.

mod archive;
mod office;

use crate::order::Name;
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

/// IPC payload for the frontend preview panel.
#[derive(serde::Serialize, Clone, Debug)]
pub struct FilePreview {
    /// Renderer key: image | pdf | audio | video | text | office | archive | folder | binary
    pub file_type: String,
    /// Text/listing body, or "asset" when the webview should load via convertFileSrc.
    /// For binary: why nothing can be shown, if there is more to say than that.
    pub content: String,
    pub size: u64,
    pub modified: u64,
}

/// How the frontend should render this preview.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PreviewKind {
    Image,
    Pdf,
    Audio,
    Video,
    Text,
    OfficePptx,
    OfficeDocx,
    OfficeXlsx,
    Archive7z,
    ArchiveZip,
    ArchiveTar,
    ArchiveGzip,
    ArchiveRar,
    /// A web page or the like that is called .xls or .doc.
    ExportedSheet,
    ExportedDocument,
    Binary,
}

const ASSET: &str = "asset";
/// Marker: frontend must load via blob from `read_preview_bytes` (not asset iframe).
/// WebView2/Edge blocks embedding PDF from asset.localhost in sandboxed/cross-origin frames.
const BLOB: &str = "blob";

const MAX_IMAGE: u64 = 25 * 1024 * 1024;
const MAX_PDF: u64 = 40 * 1024 * 1024;
const TEXT_BYTES: u64 = 48 * 1024;
const TEXT_LINES: usize = 40;
const FOLDER_ITEMS: usize = 20;
/// How rich text begins. Its source tells nobody anything.
const RTF: &str = "{\\rtf";

fn ok(file_type: &str, content: String, size: u64, modified: u64) -> FilePreview {
    FilePreview {
        file_type: file_type.to_string(),
        content,
        size,
        modified,
    }
}

fn asset_or_too_large(size: u64, max: u64) -> String {
    if size > max {
        String::new()
    } else {
        ASSET.to_string()
    }
}

/// Extension → kind registry. Add new formats here only.
fn classify(ext: &str) -> PreviewKind {
    match ext {
        // Media (asset protocol)
        "png" | "jpg" | "jpeg" | "jfif" | "gif" | "webp" | "avif" | "bmp" | "ico" | "svg" => {
            PreviewKind::Image
        }
        "pdf" => PreviewKind::Pdf,
        "mp3" | "wav" | "ogg" | "flac" | "aac" | "m4a" | "wma" | "opus" => PreviewKind::Audio,
        "mp4" | "webm" | "ogv" | "mov" | "mkv" | "avi" => PreviewKind::Video,

        // Office Open XML (text extract)
        "pptx" | "pptm" | "ppsx" | "potx" => PreviewKind::OfficePptx,
        "docx" | "docm" | "dotx" => PreviewKind::OfficeDocx,
        "xlsx" | "xlsm" | "xltx" => PreviewKind::OfficeXlsx,

        // Archives (entry list)
        "7z" => PreviewKind::Archive7z,
        "zip" | "jar" | "apk" | "epub" | "whl" | "nupkg" | "vsix" => PreviewKind::ArchiveZip,
        "tar" => PreviewKind::ArchiveTar,
        "gz" | "tgz" => PreviewKind::ArchiveGzip,
        "rar" => PreviewKind::ArchiveRar,

        // Plain / source text
        "txt" | "md" | "markdown" | "json" | "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "rs"
        | "css" | "scss" | "less" | "html" | "htm" | "vue" | "svelte" | "py" | "sh" | "bash"
        | "zsh" | "bat" | "cmd" | "ps1" | "toml" | "yaml" | "yml" | "ini" | "log" | "conf"
        | "cfg" | "xml" | "csv" | "tsv" | "c" | "cpp" | "cc" | "h" | "hpp" | "java" | "kt"
        | "go" | "rb" | "php" | "sql" | "r" | "swift" | "gitignore" | "env" | "dockerfile"
        | "makefile" => PreviewKind::Text,

        _ => PreviewKind::Binary,
    }
}

fn kind_label(kind: PreviewKind) -> &'static str {
    match kind {
        PreviewKind::Image => "image",
        PreviewKind::Pdf => "pdf",
        PreviewKind::Audio => "audio",
        PreviewKind::Video => "video",
        PreviewKind::Text => "text",
        PreviewKind::OfficePptx
        | PreviewKind::OfficeDocx
        | PreviewKind::OfficeXlsx
        | PreviewKind::ExportedSheet
        | PreviewKind::ExportedDocument => "office",
        PreviewKind::Archive7z
        | PreviewKind::ArchiveZip
        | PreviewKind::ArchiveTar
        | PreviewKind::ArchiveGzip
        | PreviewKind::ArchiveRar => "archive",
        PreviewKind::Binary => "binary",
    }
}

/// What the file really is, by its first bytes. People rename documents and
/// archives, and web systems call what they export .xls whatever it is.
fn real_kind(path: &Path, ext: &str) -> PreviewKind {
    let named = classify(ext);
    let kind = match ext {
        "doc" => PreviewKind::OfficeDocx,
        "xls" => PreviewKind::OfficeXlsx,
        "ppt" => PreviewKind::OfficePptx,
        _ => named,
    };
    let label = kind_label(kind);
    if !["office", "archive"].contains(&label) {
        return named;
    }
    let mut start = Vec::new();
    let file = std::fs::File::open(path);
    if file
        .and_then(|f| f.take(1024).read_to_end(&mut start))
        .is_err()
    {
        // The preview will say why.
        return named;
    }
    let is_tar = |start: &[u8]| start.first_chunk().is_some_and(archive::is_tar_header);
    match start.as_slice() {
        [b'P', b'K', 3, 4, ..] if label == "office" => office::kind_of_package(path, kind),
        [b'P', b'K', 3 | 5, 4 | 6, ..] => PreviewKind::ArchiveZip,
        [b'R', b'a', b'r', b'!', 0x1A, 7, ..] => PreviewKind::ArchiveRar,
        [b'7', b'z', 0xBC, 0xAF, 0x27, 0x1C, ..] => PreviewKind::Archive7z,
        [0x1F, 0x8B, ..] => PreviewKind::ArchiveGzip,
        start if is_tar(start) => PreviewKind::ArchiveTar,
        start if start.starts_with(office::OLD_OFFICE) => named,
        start if label == "office" => {
            let text = decode_text(start, start.len() == 1024).unwrap_or_default();
            match kind {
                _ if !looks_like_text(&text) || text.starts_with(RTF) => named,
                PreviewKind::OfficeXlsx => PreviewKind::ExportedSheet,
                _ => PreviewKind::ExportedDocument,
            }
        }
        _ => named,
    }
}

/// Build a folder listing preview.
fn preview_folder(
    path: &Path,
    modified: u64,
    is_hidden: &dyn Fn(&std::fs::DirEntry) -> bool,
) -> Result<FilePreview, String> {
    // Not to be called empty: the old user folder after Windows was installed
    // again cannot be read either.
    let entries = std::fs::read_dir(path).map_err(|e| read_error(&e, GONE))?;
    // The first ones as in Explorer, folders before files.
    let mut items = BTreeMap::new();
    let mut more = 0;
    for (position, entry) in entries.flatten().enumerate() {
        if is_hidden(&entry) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_dir = entry.file_type().is_ok_and(crate::commands::is_folder);
        let key = (!is_dir, Name::new(&name), position);
        if items.len() == FOLDER_ITEMS {
            more += 1;
            if items.last_key_value().is_some_and(|(last, _)| key >= *last) {
                continue;
            }
            items.pop_last();
        }
        items.insert(key, name);
    }
    let mut lines: Vec<_> = items
        .iter()
        .map(|((is_file, ..), name)| format!("{} {name}", if *is_file { "📄" } else { "📁" }))
        .collect();
    if more > 0 {
        lines.push(format!("… 另有 {more} 项未显示"));
    }
    Ok(ok("folder", lines.join("\n"), 0, modified))
}

/// UTF-8, UTF-16 with a byte order mark (Notepad's "Unicode"), Shift-JIS, which
/// the readme files of Japanese games are often in, or else GBK, which older
/// Chinese programs write. None if it is not text. `cut`: the file
/// goes on after `bytes`, which may then end inside a character.
pub fn decode_text(bytes: &[u8], cut: bool) -> Option<String> {
    let utf16 = |unit: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|b| unit([b[0], b[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xFF, 0xFE, ..] => return Some(utf16(u16::from_le_bytes)),
        [0xFE, 0xFF, ..] => return Some(utf16(u16::from_be_bytes)),
        _ => {}
    }
    if bytes.iter().take(512).any(|&b| b == 0) {
        return None;
    }
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(text) => return Some(text.to_string()),
        Err(e) if cut && e.error_len().is_none() => {
            return Some(String::from_utf8_lossy(&bytes[..e.valid_up_to()]).into_owned())
        }
        Err(_) => {}
    }
    #[cfg(target_os = "windows")]
    if hardly_utf8(&String::from_utf8_lossy(bytes)) && is_shift_jis(bytes, cut) {
        const SHIFT_JIS: u32 = 932;
        // Without half a character at the end, if the file is cut.
        let whole = &bytes[..bytes.len() - usize::from(cut)];
        let text = decode_as(SHIFT_JIS, bytes).or_else(|| decode_as(SHIFT_JIS, whole));
        if text.is_some() {
            return text;
        }
    }
    // Line by line: into the log of a program that writes UTF-8, others write
    // their messages in GBK. The end of a cut file may lack three bytes.
    let mut text = String::with_capacity(bytes.len());
    for line in bytes.split_inclusive(|&b| b == b'\n') {
        text.push_str(&decode_line(line));
    }
    if cut {
        text.truncate(text.trim_end_matches('\u{FFFD}').len());
    }
    Some(text)
}

/// A line of a text that is not all UTF-8. One damaged character, such as one
/// that a program cut in half, must not make the others unreadable.
fn decode_line(line: &[u8]) -> String {
    let utf8 = String::from_utf8_lossy(line);
    #[cfg(target_os = "windows")]
    {
        if hardly_utf8(&utf8) && !line.is_ascii() {
            return decode_damaged_gbk(line);
        }
    }
    utf8.into_owned()
}

/// GBK or Shift-JIS read as UTF-8 hardly ever gives a Chinese character or a
/// kana, but almost always something that is none.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn hardly_utf8(read: &str) -> bool {
    let bad = read.matches('\u{FFFD}').count();
    read.chars().filter(|&c| c >= '\u{800}').count() - bad <= bad
}

/// Whether all of a text can be Shift-JIS and at least a quarter of its wide
/// characters are kana. In GBK these bytes are characters that few use, such as
/// 備 and 價: there, a character that is in use as well looks like one or two
/// kana of half the width, which Japanese has seldom. A name such as 張學偉 is all
/// of these, so one or two kana prove nothing.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn is_shift_jis(mut bytes: &[u8], cut: bool) -> bool {
    let (mut wide, mut kana, mut half) = (0, 0, 0);
    while !bytes.is_empty() {
        bytes = match bytes {
            [0..=0x7F, rest @ ..] => rest,
            [0xA1..=0xDF, rest @ ..] => {
                half += 1;
                rest
            }
            [0x81..=0x9F | 0xE0..=0xFC, 0x40..=0x7E | 0x80..=0xFC, rest @ ..] => {
                wide += 1;
                if matches!(bytes, [0x82, 0x9F..=0xF1, ..] | [0x83, 0x40..=0x96, ..]) {
                    kana += 1;
                }
                rest
            }
            [0x81..=0x9F | 0xE0..=0xFC] if cut => &[],
            _ => return false,
        };
    }
    kana >= 3 && kana > half && kana * 4 >= wide
}

/// Text in GB18030, which contains GBK and GB2312; None if it is not.
#[cfg(target_os = "windows")]
fn decode_gbk(bytes: &[u8]) -> Option<String> {
    const GB18030: u32 = 54936;
    decode_as(GB18030, bytes)
}

/// None if `bytes` are not all text in this encoding of Windows.
#[cfg(target_os = "windows")]
fn decode_as(code_page: u32, bytes: &[u8]) -> Option<String> {
    use windows::Win32::Globalization::{MultiByteToWideChar, MB_ERR_INVALID_CHARS};
    // SAFETY: the binding passes both slices with their real lengths.
    unsafe {
        let len = MultiByteToWideChar(code_page, MB_ERR_INVALID_CHARS, bytes, None);
        let mut wide = vec![0u16; usize::try_from(len).ok().filter(|&n| n > 0)?];
        MultiByteToWideChar(code_page, MB_ERR_INVALID_CHARS, bytes, Some(&mut wide));
        Some(String::from_utf16_lossy(&wide))
    }
}

/// GBK where bytes that belong to no character are allowed, each shown as one
/// that cannot be read.
#[cfg(target_os = "windows")]
fn decode_damaged_gbk(mut bytes: &[u8]) -> String {
    let mut text = String::new();
    while !bytes.is_empty() {
        let mut good = 0;
        while let Some(len) = match bytes[good..] {
            [..=0x7F, ..] => Some(1),
            [0x81..=0xFE, 0x40..=0x7E | 0x80..=0xFE, ..] => Some(2),
            [0x81..=0xFE, b'0'..=b'9', 0x81..=0xFE, b'0'..=b'9', ..] => Some(4),
            _ => None,
        } {
            good += len;
        }
        let (whole, rest) = bytes.split_at(good);
        text += &decode_gbk(whole).unwrap_or_else(|| String::from_utf8_lossy(whole).into_owned());
        if !rest.is_empty() {
            text.push('\u{FFFD}');
        }
        bytes = rest.get(1..).unwrap_or_default();
    }
    text
}

fn preview_text_file(path: &Path, size: u64, modified: u64) -> FilePreview {
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) => {
            return ok("binary", read_error(&e, GONE), size, modified);
        }
    };
    let mut handle = file.take(TEXT_BYTES);
    let mut buffer = Vec::new();
    if let Err(e) = handle.read_to_end(&mut buffer) {
        return ok("binary", read_error(&e, GONE), size, modified);
    }
    let cut = (size as usize) > buffer.len();
    let Some(text) = decode_text(&buffer, cut) else {
        return ok("binary", String::new(), size, modified);
    };
    let lines: Vec<&str> = text.lines().take(TEXT_LINES).collect();
    let truncated = text.lines().nth(TEXT_LINES).is_some() || cut;
    let mut body = lines.join("\n");
    if truncated {
        body.push_str("\n…");
    }
    ok("text", body, size, modified)
}

/// Whether a file of an unknown kind was read as text and not by chance: no
/// control characters and nothing that could not be decoded.
fn looks_like_text(content: &str) -> bool {
    !content.is_empty()
        && !content
            .chars()
            .any(|c| c == '\u{FFFD}' || c.is_control() && !"\t\r\n\u{C}".contains(c))
}

fn extract_or_err(
    label: &str,
    result: Result<String, String>,
    size: u64,
    modified: u64,
) -> FilePreview {
    match result {
        Ok(content) => ok(label, content, size, modified),
        Err(e) => ok(label, format!("无法预览：{}", e), size, modified),
    }
}

/// For a path on the network, or one that leads there.
pub const NOT_LOCAL: &str = "不支持网络位置";

/// Its name is here, what is in it is not (OneDrive).
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
const IN_THE_CLOUD: &str = "文件只在云端，打开后才会下载";

/// A result can be older than the file.
pub const GONE: &str = "文件不在了，可能已移走或删除";

/// Why a file or folder cannot be read, for the user; `missing` if it does
/// not exist.
pub fn read_error(e: &std::io::Error, missing: &str) -> String {
    // ERROR_SHARING_VIOLATION and ERROR_LOCK_VIOLATION
    if cfg!(target_os = "windows") && matches!(e.raw_os_error(), Some(32 | 33)) {
        return "其他程序正在使用，暂时无法读取".to_string();
    }
    match e.kind() {
        std::io::ErrorKind::NotFound => missing.to_string(),
        std::io::ErrorKind::PermissionDenied => "没有权限查看".to_string(),
        _ => format!("读取失败：{e}"),
    }
}

/// Classify and render a single path. Caller must already enforce path safety.
pub fn build_preview(
    path: &Path,
    is_hidden: &dyn Fn(&std::fs::DirEntry) -> bool,
) -> Result<FilePreview, String> {
    let metadata = std::fs::metadata(path).map_err(|e| read_error(&e, GONE))?;
    let size = metadata.len();
    let modified = metadata
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);

    if metadata.is_dir() {
        return preview_folder(path, modified, is_hidden);
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::MetadataExt;
        // Only in the cloud (OneDrive): a glance must not download it.
        const RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;
        if metadata.file_attributes() & RECALL_ON_DATA_ACCESS != 0 {
            return Ok(ok("binary", IN_THE_CLOUD.to_string(), size, modified));
        }
    }

    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let kind = real_kind(path, &ext);
    let label = kind_label(kind);
    // Such as a download that was only begun. A player or the picture would
    // only say that it cannot be loaded. The size of a file that another program
    // keeps to itself is not known, only that it cannot be opened.
    if size == 0 && !["text", "binary"].contains(&label) && std::fs::File::open(path).is_ok() {
        return Ok(ok("binary", "文件是空的".to_string(), size, modified));
    }

    let preview = match kind {
        PreviewKind::Image => ok(label, asset_or_too_large(size, MAX_IMAGE), size, modified),
        // PDF: blob path (Edge blocks asset:// iframe PDF viewer)
        PreviewKind::Pdf => ok(
            label,
            if size > MAX_PDF {
                String::new()
            } else {
                BLOB.to_string()
            },
            size,
            modified,
        ),
        // Of any size: the player asks for the parts it needs, and the asset
        // protocol answers with at most 1 MB at a time.
        PreviewKind::Audio | PreviewKind::Video => ok(label, ASSET.to_string(), size, modified),
        PreviewKind::Text => preview_text_file(path, size, modified),
        PreviewKind::OfficePptx => {
            extract_or_err(label, office::preview_pptx(path), size, modified)
        }
        PreviewKind::OfficeDocx => {
            extract_or_err(label, office::preview_docx(path), size, modified)
        }
        PreviewKind::OfficeXlsx => {
            extract_or_err(label, office::preview_xlsx(path), size, modified)
        }
        PreviewKind::Archive7z => extract_or_err(label, archive::preview_7z(path), size, modified),
        PreviewKind::ArchiveRar => {
            extract_or_err(label, archive::preview_rar(path), size, modified)
        }
        PreviewKind::ArchiveZip => {
            extract_or_err(label, archive::preview_zip(path), size, modified)
        }
        PreviewKind::ArchiveTar => {
            extract_or_err(label, archive::preview_tar(path), size, modified)
        }
        PreviewKind::ArchiveGzip => ok(
            label,
            archive::list_tar_gz_or_hint(path, size),
            size,
            modified,
        ),
        PreviewKind::ExportedSheet | PreviewKind::ExportedDocument => {
            let sheet = kind == PreviewKind::ExportedSheet;
            match office::preview_export(path, sheet) {
                Some(content) => ok(label, content, size, modified),
                None => preview_text_file(path, size, modified),
            }
        }
        PreviewKind::Binary => {
            // Subtitles, lyrics, source code, a LICENSE…: far more kinds of
            // text files exist than `classify` can list.
            let preview = preview_text_file(path, size, modified);
            if looks_like_text(&preview.content) && !preview.content.starts_with(RTF) {
                preview
            } else {
                ok(label, String::new(), size, modified)
            }
        }
    };

    Ok(preview)
}

/// Where the path of a file leads, if that is on this computer. For every command
/// that previews, opens or shows a file.
pub fn resolve_preview_path(raw: &str, is_safe: &dyn Fn(&Path) -> bool) -> Result<PathBuf, String> {
    let path = PathBuf::from(raw);
    if !is_safe(&path) {
        return Err(NOT_LOCAL.to_string());
    }
    let path = crate::commands::real_path(&path).map_err(|e| read_error(&e, GONE))?;
    if !is_safe(&path) {
        return Err(NOT_LOCAL.to_string());
    }
    Ok(path)
}

/// Load bytes for blob-based preview (currently PDF only).
/// Hard size cap matches MAX_PDF; extension whitelist prevents arbitrary reads abuse.
pub fn read_preview_bytes(path: &Path) -> Result<Vec<u8>, String> {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    // Only formats that must use blob: (WebView2 cannot embed these via asset iframe)
    let allowed = matches!(ext.as_str(), "pdf");
    if !allowed {
        return Err(format!("不支持的预览字节类型: .{}", ext));
    }
    let meta = std::fs::metadata(path).map_err(|e| format!("无法读取元数据: {}", e))?;
    if meta.len() > MAX_PDF {
        return Err(format!(
            "文件过大（{} MB），无法内嵌预览",
            meta.len() / (1024 * 1024)
        ));
    }
    std::fs::read(path).map_err(|e| format!("无法读取文件: {}", e))
}

/// Lets the page load the one file it is about to show. The configured scope
/// only covers the user's own folders, so media on other drives would fail.
pub fn allow_media(scope: &tauri::scope::fs::Scope, path: &Path, preview: &FilePreview) {
    if [ASSET, BLOB].contains(&preview.content.as_str()) && !scope.is_allowed(path) {
        if let Err(e) = scope.allow_file(path) {
            eprintln!("[FromZero] No preview of {}: {e}", path.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_is_gone_is_called_gone() {
        let gone = std::env::temp_dir().join("fz-never-existed.txt");
        let error = resolve_preview_path(gone.to_str().unwrap(), &|_| true).unwrap_err();
        assert_eq!(error, GONE);
    }

    #[test]
    fn a_folder_shows_its_first_names_and_counts_the_rest() {
        let dir = std::env::temp_dir().join(format!("fz-{}-folder", std::process::id()));
        std::fs::create_dir_all(dir.join("练习")).unwrap();
        for i in 1..=19 {
            std::fs::write(dir.join(format!("第{i}章.txt")), b"x").unwrap();
        }
        let lines = || -> Vec<String> {
            let preview = build_preview(&dir, &|entry| entry.file_name() == "hidden").unwrap();
            preview.content.lines().map(str::to_string).collect()
        };
        let mut wanted = vec!["📁 练习".to_string()];
        wanted.extend((1..=19).map(|i| format!("📄 第{i}章.txt")));
        std::fs::write(dir.join("hidden"), b"x").unwrap();
        assert_eq!(lines(), wanted);
        for i in 20..=22 {
            std::fs::write(dir.join(format!("第{i}章.txt")), b"x").unwrap();
        }
        wanted.push("… 另有 3 项未显示".to_string());
        assert_eq!(lines(), wanted);
        std::fs::remove_dir_all(&dir).unwrap();
        // One that cannot be read is not empty.
        assert_eq!(preview_folder(&dir, 0, &|_| false).unwrap_err(), GONE);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn a_folder_without_permission_is_not_called_empty() {
        let dir = std::env::temp_dir().join(format!("fz-{}-closed", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // S-1-1-0 is everyone; RD is the right to list.
        let icacls = |args: [&str; 2]| {
            let mut command = std::process::Command::new("icacls");
            assert!(command.arg(&dir).args(args).status().unwrap().success());
        };
        icacls(["/deny", "*S-1-1-0:(RD)"]);
        let preview = build_preview(&dir, &|_| false);
        icacls(["/remove:d", "*S-1-1-0"]);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(preview.unwrap_err(), "没有权限查看");
    }

    #[test]
    fn text_encodings() {
        let text = |bytes: &[u8]| decode_text(bytes, false);
        assert_eq!(text("说明\r\n".as_bytes()).unwrap(), "说明\r\n");
        assert_eq!(text(b"\xEF\xBB\xBFa").unwrap(), "a");
        assert_eq!(text(b"\xFF\xFE\xF4\x8B\x0EfA\0").unwrap(), "说明A");
        assert_eq!(text(b"\xFE\xFF\x8B\xF4\0A").unwrap(), "说A");
        assert_eq!(text(b"MZ\0\0"), None);
        // UTF-8 cut inside the second character.
        assert_eq!(decode_text(&"说明".as_bytes()[..5], true).unwrap(), "说");
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn a_file_another_program_keeps_to_itself_is_said_to_be_in_use() {
        use std::os::windows::fs::OpenOptionsExt;
        for name in ["a.log", "a.docx", "a.unknown"] {
            let path = std::env::temp_dir().join(format!("fz-{}-used-{name}", std::process::id()));
            let mut options = std::fs::OpenOptions::new();
            let held = options.write(true).create(true).share_mode(0).open(&path);
            let preview = build_preview(&path, &|_| false).unwrap();
            drop(held.unwrap());
            std::fs::remove_file(&path).unwrap();
            assert!(preview.content.contains("其他程序正在使用"), "{preview:?}");
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn gbk_text_is_readable() {
        // 安装说明 in GBK, as old programs write their readme files.
        let gbk = b"\xB0\xB2\xD7\xB0\xCB\xB5\xC3\xF7";
        assert_eq!(decode_text(gbk, false).unwrap(), "安装说明");
        assert_eq!(decode_text(&gbk[..7], true).unwrap(), "安装说");
        // A log with one name cut in the middle, 户 without its second byte.
        let damaged = b"\xD3\xC3\xBB\n\xB0\xB2\xD7\xB0";
        assert_eq!(decode_text(damaged, false).unwrap(), "用\u{FFFD}\n安装");
        // UTF-8 with a line in GBK between, and with a character cut in half.
        let mixed = [
            "登录成功\n".as_bytes(),
            gbk,
            b"\n",
            &"登录成功".as_bytes()[..11],
        ];
        let text = decode_text(&mixed.concat(), false).unwrap();
        assert_eq!(text, "登录成功\n安装说明\n登录成\u{FFFD}");
        // Neither UTF-8 nor GBK: shown as before.
        assert_eq!(decode_text(b"caf\xE9", false).unwrap(), "caf\u{FFFD}");
    }

    #[test]
    fn shift_jis_is_told_from_gbk_by_its_kana() {
        // はじめに, セーブデータ and 動作環境 in Shift-JIS.
        let hajimeni = b"\x82\xCD\x82\xB6\x82\xDF\x82\xC9";
        let save = b"\x83Z\x81[\x83u\x83f\x81[\x83^";
        let system = b"\x93\xAE\x8D\xEC\x8A\xC2\x8B\xAB";
        for text in [&hajimeni[..], save, &[&save[..], b"\r\n", system].concat()] {
            assert!(is_shift_jis(text, false));
        }
        assert!(is_shift_jis(&hajimeni[..7], true) && !is_shift_jis(&hajimeni[..7], false));
        // Only Chinese characters could be either; 安装说明 is GBK, and はじめに
        // in UTF-8 only looks like Shift-JIS.
        for text in [&system[..], b"\xB0\xB2\xD7\xB0\xCB\xB5\xC3\xF7", b"abc"] {
            assert!(!is_shift_jis(text, false));
        }
        // 備份, 設備清單 and 周傑倫 - 青花瓷 in GBK, as names in a zip file: one
        // character of each looks like a kana.
        for text in [
            &b"\x82\xE4\xB7\xDD"[..],
            b"\xD4O\x82\xE4\xC7\xE5\x86\xCE",
            b"\xD6\xDC\x82\xDC\x82\x90 - \xC7\xE0\xBB\xA8\xB4\xC9",
            // 內側 and 張學偉.
            b"\x83\xC8\x82\xC8",
            b"\x8F\x88\x8CW\x82\xA5",
        ] {
            assert!(!is_shift_jis(text, false), "{text:x?}");
        }
        assert!(!hardly_utf8("はじめ\u{FFFD}"));
        #[cfg(target_os = "windows")]
        {
            let text = |bytes: &[u8], cut| decode_text(bytes, cut).unwrap();
            assert_eq!(text(hajimeni, false), "はじめに");
            assert_eq!(text(&hajimeni[..7], true), "はじめ");
            assert_eq!(
                text(&[&save[..], b"\n", system].concat(), false),
                "セーブデータ\n動作環境"
            );
            let damaged = &"はじめに".as_bytes()[..11];
            assert_eq!(text(damaged, false), "はじめ\u{FFFD}");
        }
    }

    #[test]
    fn unknown_files_are_shown_if_they_are_text() {
        let preview = |name: &str, bytes: &[u8]| {
            let path = std::env::temp_dir().join(format!("fz-{}-{name}", std::process::id()));
            std::fs::write(&path, bytes).unwrap();
            let preview = build_preview(&path, &|_| false).unwrap();
            std::fs::remove_file(&path).unwrap();
            (preview.file_type, preview.content)
        };
        let text = |content: &str| ("text".to_string(), content.to_string());
        let nothing = ("binary".to_string(), String::new());
        let subtitles = "1\n00:00:01,000 --> 00:00:02,000\n你好";
        assert_eq!(preview("a.srt", subtitles.as_bytes()), text(subtitles));
        assert_eq!(preview("LICENSE", b"MIT"), text("MIT"));
        assert_eq!(preview("a.dat", b"MZ\x90\0\x03"), nothing);
        assert_eq!(preview("b.dat", b"\x01\x02abc"), nothing);
        assert_eq!(preview("c.dat", b"ab\xFF\xFF\x80c"), nothing);
        assert_eq!(preview("empty", b""), nothing);
        assert_eq!(preview("a.rtf", b"{\\rtf1 x}"), nothing);
    }

    #[test]
    fn files_with_the_wrong_name_are_shown_as_what_they_are() {
        use std::io::Write;
        let package = |entry: &str, content: &str| {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            let options = zip::write::SimpleFileOptions::default();
            zip.start_file(entry, options).unwrap();
            zip.write_all(content.as_bytes()).unwrap();
            zip.finish().unwrap().into_inner()
        };
        let word = package("word/document.xml", "<w:p><w:t>合同</w:t></w:p>");
        let sheet = "<sheetData><row><c><v>7</v></c></row></sheetData>";
        let sheet = package("xl/worksheets/sheet1.xml", sheet);
        let zip = package("a.txt", "a");
        let page = "<html><table><tr><td>姓名</td><td>工资</td></tr></table></html>".as_bytes();
        let preview = |name: &str, bytes: &[u8]| {
            let path = std::env::temp_dir().join(format!("fz-{}-wrong-{name}", std::process::id()));
            std::fs::write(&path, bytes).unwrap();
            let preview = build_preview(&path, &|_| false).unwrap();
            std::fs::remove_file(&path).unwrap();
            (preview.file_type, preview.content)
        };
        for (name, bytes, kind, content) in [
            ("a.doc", &word[..], "office", "📝 Word 文档\n\n合同"),
            ("a.docx", &sheet, "office", "📊 Excel 工作表预览\n\n7"),
            ("a.xls", &sheet, "office", "📊 Excel 工作表预览\n\n7"),
            ("b.xls", page, "office", "📊 Excel 工作表预览\n\n姓名\t工资"),
            (
                "b.xlsx",
                page,
                "office",
                "📊 Excel 工作表预览\n\n姓名\t工资",
            ),
            ("b.doc", page, "office", "📝 Word 文档\n\n姓名\t工资"),
            (
                "c.xls",
                b"a\tb\n1\t2",
                "office",
                "📊 Excel 工作表预览\n\na\tb\n1\t2",
            ),
            ("d.xls", b"a,b\n1,2", "text", "a,b\n1,2"),
            ("d.xlsx", b"a,b\n1,2", "text", "a,b\n1,2"),
            ("e.doc", b"{\\rtf1 x}", "binary", ""),
            ("f.xls", b"\xD0\xCF\x11\xE0 old", "binary", ""),
            ("g.zip", b"", "binary", "文件是空的"),
            ("g.jpg", b"", "binary", "文件是空的"),
        ] {
            let found = preview(name, bytes);
            assert_eq!(found, (kind.to_string(), content.to_string()), "{name}");
        }
        for name in ["a.rar", "a.7z", "a.tar", "a.gz"] {
            let (kind, content) = preview(name, &zip);
            assert_eq!(kind, "archive");
            assert!(content.contains("📄 a.txt"), "{name}: {content}");
        }
        let (_, content) = preview("a.zip", b"Rar!\x1a\x07\x00");
        assert!(content.contains("RAR"), "{content}");
    }

    #[test]
    fn long_films_and_recordings_are_played() {
        for (name, kind) in [("film.mp4", "video"), ("concert.wav", "audio")] {
            let path = std::env::temp_dir().join(format!("fz-{}-{name}", std::process::id()));
            // Sparse: only its length is large.
            let file = std::fs::File::create(&path).unwrap();
            file.set_len(3 * 1024 * 1024 * 1024).unwrap();
            let preview = build_preview(&path, &|_| false).unwrap();
            std::fs::remove_file(&path).unwrap();
            assert_eq!(
                (preview.file_type.as_str(), &*preview.content),
                (kind, ASSET)
            );
        }
    }

    #[test]
    fn classify_common_exts() {
        assert_eq!(classify("png"), PreviewKind::Image);
        assert_eq!(classify("jfif"), PreviewKind::Image);
        assert_eq!(classify("avif"), PreviewKind::Image);
        assert_eq!(classify("pdf"), PreviewKind::Pdf);
        assert_eq!(classify("pptx"), PreviewKind::OfficePptx);
        assert_eq!(classify("7z"), PreviewKind::Archive7z);
        assert_eq!(classify("zip"), PreviewKind::ArchiveZip);
        assert_eq!(classify("rs"), PreviewKind::Text);
        assert_eq!(classify("exe"), PreviewKind::Binary);
    }
}
