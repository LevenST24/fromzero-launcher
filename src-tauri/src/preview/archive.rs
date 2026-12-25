//! List archive contents for the preview panel (no full extract).
//!
//! ZIP/7z only need the central directory / header — multi‑GB packs are fine.
//! We never decompress member payloads for preview, except to step over them
//! in a .tar.gz.

use super::{read_error, GONE};
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::time::{Duration, Instant};

const DAMAGED: &str = "压缩包不完整，或已损坏";

/// How many member paths to show in the panel (not a size limit on the archive).
const MAX_ENTRIES_LIST: usize = 60;
/// TAR and RAR have no table of contents: their headers sit between the files.
/// Stop looking after this long (we still show "at least N items").
const SCAN_TIME: Duration = Duration::from_millis(400);

fn format_size(bytes: u64) -> String {
    if bytes == 0 {
        return "—".to_string();
    }
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut size = bytes as f64;
    let mut i = 0;
    while size >= 1024.0 && i < UNITS.len() - 1 {
        size /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{} {}", bytes, UNITS[i])
    } else {
        format!("{:.1} {}", size, UNITS[i])
    }
}

fn format_listing(
    kind_label: &str,
    archive_bytes: u64,
    total: usize,
    total_is_exact: bool,
    entries: &[(bool, String, u64)],
) -> String {
    let mut out = String::new();
    let count_label = if total_is_exact {
        format!("共 {} 项", total)
    } else {
        format!("至少 {} 项", total)
    };
    out.push_str(&format!(
        "📦 {} · {} · 大小 {}\n\n",
        kind_label,
        count_label,
        format_size(archive_bytes)
    ));
    for (is_dir, name, size) in entries {
        let icon = if *is_dir { "📁" } else { "📄" };
        if *is_dir {
            out.push_str(&format!("{} {}\n", icon, name));
        } else {
            out.push_str(&format!("{} {}  ({})\n", icon, name, format_size(*size)));
        }
    }
    if total > entries.len() {
        let more = total - entries.len();
        out.push_str(&format!("\n… 另有 {} 项未显示", more));
    }
    out.trim_end().to_string()
}

/// ZIP / JAR / APK / EPUB / (etc.). Not with the `zip` crate, which reads the
/// whole table of contents before it lists the first entry, and looks for one
/// through all of a file that has none: a half-copied one of many GB, or a RAR
/// that is only called .zip.
pub fn preview_zip(path: &Path) -> Result<String, String> {
    let mut file = std::fs::File::open(path).map_err(|e| read_error(&e, GONE))?;
    let archive_bytes = file.metadata().map_or(0, |m| m.len());
    let (table, total) = zip_table(&mut file, archive_bytes).ok_or(DAMAGED)?;
    let mut entries = Vec::new();
    if total > 0 {
        file.seek(SeekFrom::Start(table)).map_err(|_| DAMAGED)?;
        let mut table = BufReader::new(file);
        entries.extend((0..total.min(MAX_ENTRIES_LIST)).map_while(|_| zip_entry(&mut table)));
        if entries.is_empty() {
            return Err(DAMAGED.to_string());
        }
    }
    entries.retain(|(_, name, _)| !name.is_empty());
    sort_entries(&mut entries);
    Ok(format_listing(
        "ZIP 压缩包",
        archive_bytes,
        total,
        true,
        &entries,
    ))
}

const ZIP_ENTRY: &[u8] = b"PK\x01\x02";

/// Little-endian, as all numbers in a zip; None beyond the end.
fn number(bytes: &[u8], at: usize, len: usize) -> Option<u64> {
    let bytes = bytes.get(at..at + len)?;
    Some(bytes.iter().rev().fold(0, |n, &b| n << 8 | u64::from(b)))
}

/// Where the table of contents starts and how many entries it has. The note
/// that says so ends the file, but for a comment of at most 64 KB.
fn zip_table(file: &mut std::fs::File, size: u64) -> Option<(u64, usize)> {
    const END: usize = 22;
    /// From 4 GB or 65535 entries on, a larger note and a pointer to it stand
    /// before that one.
    const LOCATOR: usize = 20;
    const LARGE_END: u64 = 56;
    let mut read = |at: u64, len: u64| {
        let mut bytes = Vec::new();
        file.seek(SeekFrom::Start(at)).ok()?;
        file.by_ref().take(len).read_to_end(&mut bytes).ok()?;
        Some(bytes)
    };
    let tail_at = size.saturating_sub((LOCATOR + END + 0xFFFF) as u64);
    let tail = read(tail_at, size - tail_at)?;
    let end = (0..=tail.len().checked_sub(END)?).rev().find(|&at| {
        tail[at..].starts_with(b"PK\x05\x06")
            && number(&tail, at + 20, 2).is_some_and(|n| at + END + n as usize <= tail.len())
    })?;
    let mut total = number(&tail, end + 10, 2)?;
    let mut table_size = number(&tail, end + 12, 4)?;
    let mut table = number(&tail, end + 16, 4)?;
    let mut table_end = tail_at + end as u64;
    let locator = end.checked_sub(LOCATOR).map(|at| &tail[at..]);
    if let Some(locator) = locator.filter(|l| l.starts_with(b"PK\x06\x07")) {
        let just_before = table_end.checked_sub(LOCATOR as u64 + LARGE_END);
        for at in [number(locator, 8, 8), just_before].into_iter().flatten() {
            let large = read(at, LARGE_END)?;
            if large.starts_with(b"PK\x06\x06") {
                total = number(&large, 32, 8)?;
                table_size = number(&large, 40, 8)?;
                table = number(&large, 48, 8)?;
                table_end = at;
                break;
            }
        }
    }
    if total == 0 {
        return Some((0, 0));
    }
    // Something may stand before the first file, and all positions be too
    // small by its length; or in a split archive count from another part.
    let before_end = table_end.checked_sub(table_size);
    let mut starts = [Some(table), before_end].into_iter().flatten();
    let start = starts.find(|&at| read(at, 4).is_some_and(|start| start == ZIP_ENTRY))?;
    Some((start, total.try_into().ok()?))
}

/// The next entry of the table of contents: folder or not, name and size.
fn zip_entry(table: &mut impl Read) -> Option<(bool, String, u64)> {
    let mut start = [0; 46];
    table.read_exact(&mut start).ok()?;
    if !start.starts_with(ZIP_ENTRY) {
        return None;
    }
    let mut field = |at| {
        let mut bytes = vec![0; number(&start, at, 2)? as usize];
        table.read_exact(&mut bytes).ok()?;
        Some(bytes)
    };
    let (mut name, notes, _comment) = (field(28)?, field(30)?, field(32)?);
    let mut size = number(&start, 24, 4)?;
    let mut notes = notes.as_slice();
    while let (Some(kind), Some(len)) = (number(notes, 0, 2), number(notes, 2, 2)) {
        let (note, rest) = notes.split_at((4 + len as usize).min(notes.len()));
        notes = rest;
        match kind {
            // 4 GB and more.
            1 if size == 0xFFFF_FFFF => size = number(note, 4, 8).unwrap_or(size),
            // The name in UTF-8, unless somebody has changed the other since.
            0x7075 if note.len() > 9 => {
                let mut crc = flate2::Crc::new();
                crc.update(&name);
                if number(note, 5, 4) == Some(crc.sum().into()) {
                    name = note[9..].to_vec();
                }
            }
            _ => {}
        }
    }
    // Zip files made by Chinese Windows name their entries in GBK.
    let name = super::decode_text(&name, false)
        .unwrap_or_else(|| String::from_utf8_lossy(&name).into_owned())
        .replace('\\', "/");
    let display = name.trim_end_matches('/').to_string();
    Some((name.ends_with('/'), display, size))
}

/// Folders first, then by name.
fn sort_entries(entries: &mut [(bool, String, u64)]) {
    // Cached: a 7z can have hundreds of thousands.
    entries.sort_by_cached_key(|(is_dir, name, _)| (!is_dir, name.to_lowercase()));
}

/// 7z archive listing via sevenz-rust2 (header/metadata only, no member extract).
pub fn preview_7z(path: &Path) -> Result<String, String> {
    let meta = std::fs::metadata(path).map_err(|e| read_error(&e, GONE))?;
    let archive_bytes = meta.len();

    use sevenz_rust2::{ArchiveReader, Error, Password};

    // Opens and parses the 7z header; solid multi‑GB archives are OK for listing.
    // Encrypted names come out as a method this build cannot unpack.
    let reader = ArchiveReader::open(path, Password::empty()).map_err(|e| match e {
        Error::FileOpen(e, _) => read_error(&e, GONE),
        Error::UnsupportedCompressionMethod(name) if name.contains("AES") => {
            "这个 7z 的文件名也加密了，要输入密码才能看到".to_string()
        }
        _ => DAMAGED.to_string(),
    })?;

    let files = &reader.archive().files;
    let total = files.len();
    let mut entries: Vec<(bool, String, u64)> = files
        .iter()
        .map(|e| {
            let name = e.name.replace('\\', "/");
            let is_dir = e.is_directory || name.ends_with('/');
            let display = name.trim_end_matches('/').to_string();
            (is_dir, display, e.size)
        })
        .filter(|(_, name, _)| !name.is_empty())
        .collect();

    sort_entries(&mut entries);
    let shown: Vec<_> = entries.into_iter().take(MAX_ENTRIES_LIST).collect();

    Ok(format_listing(
        "7z 压缩包",
        archive_bytes,
        total,
        true,
        &shown,
    ))
}

fn preview_gzip_hint(path: &Path, size: u64) -> String {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "archive.gz".to_string());
    format!(
        "📦 GZIP 压缩文件\n\n📄 {}\n大小：{}\n\n（里面只有一个文件）",
        name,
        format_size(size)
    )
}

/// What a walk through the headers of a TAR or RAR found.
struct Scan {
    until: Instant,
    /// Folders first, then by name; only the first MAX_ENTRIES_LIST found.
    entries: Vec<(bool, String, u64)>,
    total: usize,
    complete: bool,
    /// It ends in the middle, like one that was not downloaded to the end.
    cut: bool,
    /// Only one part of an archive in several files.
    part: bool,
    /// Where the last header of a RAR starts.
    header_at: u64,
}

impl Scan {
    fn new() -> Self {
        Self {
            until: Instant::now() + SCAN_TIME,
            entries: Vec::new(),
            total: 0,
            complete: true,
            cut: false,
            part: false,
            header_at: 0,
        }
    }

    fn add(&mut self, is_dir: bool, name: &str, size: u64) {
        self.total += 1;
        if self.entries.len() < MAX_ENTRIES_LIST {
            let name = name.replace('\\', "/").trim_end_matches('/').to_string();
            self.entries.push((is_dir, name, size));
        }
    }

    /// The listing, and why there is more than that if there is.
    fn text(mut self, label: &str, archive_bytes: u64) -> String {
        let rest = if self.cut {
            "… 文件不完整，后面的内容读不到"
        } else if self.part {
            "… 这是分卷，其余内容在别的分卷里"
        } else if !self.complete && self.total == self.entries.len() {
            "… 条目过多，仅展示部分"
        } else {
            ""
        };
        self.complete &= !self.cut && !self.part;
        let text = self.listing(label, archive_bytes) + "\n\n" + rest;
        text.trim_end().to_string()
    }

    /// False once the time is up; what follows stays uncounted.
    fn go_on(&mut self) -> bool {
        self.complete = Instant::now() < self.until;
        self.complete
    }

    fn listing(mut self, label: &str, archive_bytes: u64) -> String {
        sort_entries(&mut self.entries);
        format_listing(
            label,
            archive_bytes,
            self.total,
            self.complete,
            &self.entries,
        )
    }
}

/// Uncompressed .tar.
pub fn preview_tar(path: &Path) -> Result<String, String> {
    let file = std::fs::File::open(path).map_err(|e| read_error(&e, GONE))?;
    let size = file.metadata().map_or(0, |m| m.len());
    let scan = scan_tar(BufReader::new(file), |file, n, _| {
        // It can also go to where the file has long ended.
        file.seek_relative(n as i64).is_ok()
            && std::io::Seek::stream_position(file).is_ok_and(|at| at <= size)
    });
    if scan.total == 0 {
        return Err(DAMAGED.to_string());
    }
    Ok(scan.text("TAR 压缩包", size))
}

/// .tar.gz / .tgz list like a .tar; any other .gz is one packed file.
pub fn list_tar_gz_or_hint(path: &Path, size: u64) -> String {
    let Ok(file) = std::fs::File::open(path) else {
        return preview_gzip_hint(path, size);
    };
    let unpacked = flate2::read::MultiGzDecoder::new(BufReader::new(file));
    let scan = scan_tar(unpacked, |unpacked, mut n, until| {
        let mut buf = [0; 64 * 1024];
        while n > 0 && Instant::now() < until {
            let want = n.min(buf.len() as u64) as usize;
            if unpacked.read_exact(&mut buf[..want]).is_err() {
                return false;
            }
            n -= want as u64;
        }
        true
    });
    if scan.total == 0 {
        return preview_gzip_hint(path, size);
    }
    scan.text("TAR.GZ 压缩包", size)
}

/// Walk the headers of a tar. `skip` steps over that many bytes, and may stop
/// early when the time is up. False if there are not so many.
fn scan_tar<R: Read>(mut tar: R, skip: impl Fn(&mut R, u64, Instant) -> bool) -> Scan {
    /// Room for the longest path and then some; larger notes are skipped.
    const MAX_NOTE: u64 = 64 * 1024;
    let mut scan = Scan::new();
    let mut header = [0u8; 512];
    // Said by an entry of its own just before the file it is about.
    let (mut long_name, mut long_size) = (None, None);

    while scan.go_on() {
        let mut start = Vec::with_capacity(header.len());
        let read = tar.by_ref().take(512).read_to_end(&mut start);
        match (read, start.try_into()) {
            (Ok(_), Ok(whole)) => header = whole,
            // Some just end, but not within a header.
            (read, _) => {
                scan.cut = !matches!(read, Ok(0));
                break;
            }
        }
        // Anything but a header, an end marker (zeros) included, ends the list.
        if !is_tar_header(&header) {
            break;
        }
        let size = long_size
            .take()
            .unwrap_or_else(|| tar_number(&header[124..136]));
        let padding = size.next_multiple_of(512) - size;
        match header[156] {
            // The next file's name (GNU), or its attributes (POSIX).
            kind @ (b'L' | b'x') if size <= MAX_NOTE => {
                let mut note = vec![0; (size + padding) as usize];
                if tar.read_exact(&mut note).is_err() {
                    scan.cut = true;
                    break;
                }
                note.truncate(size as usize);
                if kind == b'L' {
                    long_name = Some(tar_text(&note));
                } else {
                    for (key, value) in pax_records(&note) {
                        match key {
                            b"path" => long_name = Some(tar_text(value)),
                            b"size" => {
                                long_size =
                                    std::str::from_utf8(value).ok().and_then(|v| v.parse().ok())
                            }
                            _ => {}
                        }
                    }
                }
                continue;
            }
            b'L' | b'K' | b'x' | b'g' => {}
            kind => {
                let name = long_name.take().unwrap_or_else(|| {
                    let name = tar_text(&header[..100]);
                    match tar_text(&header[345..500]) {
                        // Only POSIX tars keep the start of the path there.
                        folder if &header[257..263] == b"ustar\0" && !folder.is_empty() => {
                            format!("{folder}/{name}")
                        }
                        _ => name,
                    }
                });
                scan.add(kind == b'5' || name.ends_with('/'), &name, size);
            }
        }
        if !skip(&mut tar, size.saturating_add(padding), scan.until) {
            scan.cut = true;
            break;
        }
    }
    scan
}

/// The header's own checksum: the sum of its bytes, its place taken as blanks.
pub fn is_tar_header(header: &[u8; 512]) -> bool {
    let sum = |bytes: &[u8]| bytes.iter().map(|&b| u64::from(b)).sum::<u64>();
    let total = sum(&header[..148]) + 8 * u64::from(b' ') + sum(&header[156..]);
    header[0] != 0 && tar_number(&header[148..156]) == total
}

/// Octal digits, or for sizes from 8 GB up a marked binary number.
fn tar_number(field: &[u8]) -> u64 {
    if field[0] & 0x80 != 0 {
        return field[1..]
            .iter()
            .fold(0, |n, &b| n.wrapping_mul(256) + u64::from(b));
    }
    field
        .iter()
        .skip_while(|&&b| b == b' ')
        .take_while(|b| (b'0'..=b'7').contains(b))
        .fold(0, |n, &b| n * 8 + u64::from(b - b'0'))
}

fn tar_text(field: &[u8]) -> String {
    let text = field.split(|&b| b == 0).next().unwrap_or_default();
    super::decode_text(text, false).unwrap_or_default()
}

/// "30 path=folder/name.txt\n", one after the other.
fn pax_records(mut note: &[u8]) -> Vec<(&[u8], &[u8])> {
    let mut records = Vec::new();
    while let Some(space) = note.iter().position(|&b| b == b' ') {
        let len = std::str::from_utf8(&note[..space]).map(|n| n.parse::<usize>());
        let Ok(Ok(len)) = len else { break };
        let Some(record) = note.get(space + 1..len.saturating_sub(1)) else {
            break;
        };
        if let Some(equals) = record.iter().position(|&b| b == b'=') {
            records.push((&record[..equals], &record[equals + 1..]));
        }
        note = note.get(len..).unwrap_or_default();
    }
    records
}

/// RAR 5 and the older RAR 4 (WinRAR 4 and before).
pub fn preview_rar(path: &Path) -> Result<String, String> {
    let file = std::fs::File::open(path).map_err(|e| read_error(&e, GONE))?;
    let size = file.metadata().map_or(0, |m| m.len());
    let mut rar = BufReader::new(file);
    let mut scan = Scan::new();
    let mut magic = [0; 7];
    let found = match rar.read_exact(&mut magic).map(|()| &magic) {
        Ok(b"Rar!\x1a\x07\x00") => scan_rar4(&mut rar, &mut scan),
        Ok(b"Rar!\x1a\x07\x01") => {
            let _ = rar.seek_relative(1);
            scan_rar5(&mut rar, &mut scan)
        }
        _ => return Err(DAMAGED.to_string()),
    };
    // Old ones just end, but not within a header or before a file does.
    scan.cut = matches!(found, Err(RarStop::End)) && scan.header_at != size;
    match found {
        // A damaged end still leaves the names before it.
        Ok(()) | Err(RarStop::End) => Ok(scan.text("RAR 压缩包", size)),
        Err(RarStop::Locked) => Err("这个 RAR 的文件名也加密了，要输入密码才能看到".to_string()),
    }
}

enum RarStop {
    /// Nothing more to read, or nothing that makes sense.
    End,
    /// The headers themselves are encrypted.
    Locked,
}

impl From<std::io::Error> for RarStop {
    fn from(_: std::io::Error) -> Self {
        Self::End
    }
}

fn scan_rar4(rar: &mut BufReader<std::fs::File>, scan: &mut Scan) -> Result<(), RarStop> {
    const MAIN: u8 = 0x73;
    const FILE: u8 = 0x74;
    const END: u8 = 0x7B;
    while scan.go_on() {
        scan.header_at = std::io::Seek::stream_position(rar)?;
        // Checksum, kind, flags, size of this header.
        let mut start = [0; 7];
        rar.read_exact(&mut start)?;
        let flags = u16::from_le_bytes([start[3], start[4]]);
        let len = u16::from_le_bytes([start[5], start[6]]) as usize;
        let mut rest = vec![0; len.checked_sub(7).ok_or(RarStop::End)?];
        rar.read_exact(&mut rest)?;
        let number = |at: usize, len: usize| {
            let bytes = rest.get(at..at + len)?;
            Some(bytes.iter().rev().fold(0, |n, &b| n << 8 | u64::from(b)))
        };
        let mut data = if flags & 0x8000 != 0 {
            number(0, 4).ok_or(RarStop::End)?
        } else {
            0
        };
        match start[2] {
            MAIN if flags & 0x80 != 0 => return Err(RarStop::Locked),
            MAIN => scan.part = flags & 1 != 0,
            END => break,
            FILE => {
                let (mut size, mut name_at) = (number(4, 4).ok_or(RarStop::End)?, 25);
                // Files from 4 GB up keep the rest of both sizes here.
                if flags & 0x100 != 0 {
                    data |= number(25, 4).ok_or(RarStop::End)? << 32;
                    size |= number(29, 4).ok_or(RarStop::End)? << 32;
                    name_at = 33;
                }
                let name_len = number(19, 2).ok_or(RarStop::End)? as usize;
                let name = rest.get(name_at..name_at + name_len).ok_or(RarStop::End)?;
                scan.add(flags & 0xE0 == 0xE0, &rar4_name(name, flags), size);
            }
            _ => {}
        }
        rar.seek_relative(data as i64)?;
    }
    Ok(())
}

/// Either plain (UTF-8 or the packer's own encoding), or that and, after a
/// zero, how to turn it into UTF-16.
fn rar4_name(field: &[u8], flags: u16) -> String {
    let plain_end = field.iter().position(|&b| b == 0);
    let Some(end) = plain_end.filter(|_| flags & 0x200 != 0) else {
        return super::decode_text(field, false).unwrap_or_default();
    };
    let (plain, mut code) = (&field[..end], field[end + 1..].iter().copied());
    let mut name: Vec<u16> = Vec::new();
    let mut unpack = || -> Option<()> {
        let high = u16::from(code.next()?) << 8;
        loop {
            // Four steps of two bits each.
            let steps = code.next()?;
            for shift in [6, 4, 2, 0] {
                match steps >> shift & 3 {
                    0 => name.push(code.next()?.into()),
                    1 => name.push(high | u16::from(code.next()?)),
                    2 => name.push(u16::from_le_bytes([code.next()?, code.next()?])),
                    _ => {
                        // A run copied from the plain name, shifted or not.
                        let run = code.next()?;
                        let (add, high) = if run & 0x80 != 0 {
                            (code.next()?, high)
                        } else {
                            (0, 0)
                        };
                        for _ in 0..(run & 0x7F) + 2 {
                            let byte = plain.get(name.len())?.wrapping_add(add);
                            name.push(high | u16::from(byte));
                        }
                    }
                }
            }
        }
    };
    unpack();
    String::from_utf16_lossy(&name)
}

fn scan_rar5(rar: &mut BufReader<std::fs::File>, scan: &mut Scan) -> Result<(), RarStop> {
    const MAIN: u64 = 1;
    const FILE: u64 = 2;
    const ENCRYPTED: u64 = 4;
    const END: u64 = 5;
    const MAX_HEADER: u64 = 2 * 1024 * 1024;
    while scan.go_on() {
        scan.header_at = std::io::Seek::stream_position(rar)?;
        rar.seek_relative(4)?; // checksum
        let len = rar_number(rar)?;
        if len > MAX_HEADER {
            return Err(RarStop::End);
        }
        let mut header = vec![0; len as usize];
        rar.read_exact(&mut header)?;
        let mut header = header.as_slice();
        let kind = rar_number(&mut header)?;
        let flags = rar_number(&mut header)?;
        if flags & 1 != 0 {
            rar_number(&mut header)?; // size of the extras at the end
        }
        let data = if flags & 2 != 0 {
            rar_number(&mut header)?
        } else {
            0
        };
        match kind {
            ENCRYPTED => return Err(RarStop::Locked),
            MAIN => scan.part = rar_number(&mut header)? & 1 != 0,
            END => break,
            FILE => {
                let about = rar_number(&mut header)?;
                let size = rar_number(&mut header)?;
                rar_number(&mut header)?; // attributes
                let fixed = if about & 2 != 0 { 4 } else { 0 } + if about & 4 != 0 { 4 } else { 0 };
                header = header.get(fixed..).ok_or(RarStop::End)?; // time, checksum
                rar_number(&mut header)?; // compression
                rar_number(&mut header)?; // system it was made on
                let name_len = rar_number(&mut header)? as usize;
                let name = header.get(..name_len).ok_or(RarStop::End)?;
                scan.add(about & 1 != 0, &String::from_utf8_lossy(name), size);
            }
            _ => {}
        }
        rar.seek_relative(data as i64)?;
    }
    Ok(())
}

/// Seven bits a byte, lowest first; the top bit says that more follow.
fn rar_number(from: &mut impl Read) -> Result<u64, RarStop> {
    let mut number = 0;
    for shift in (0..64).step_by(7) {
        let mut byte = [0];
        from.read_exact(&mut byte)?;
        number |= u64::from(byte[0] & 0x7F) << shift;
        if byte[0] & 0x80 == 0 {
            return Ok(number);
        }
    }
    Err(RarStop::End)
}

#[cfg(test)]
mod tests {
    use super::*;

    type Preview = fn(&Path) -> Result<String, String>;

    fn preview_of(label: &str, preview: Preview, bytes: &[u8]) -> Result<String, String> {
        let path = std::env::temp_dir().join(format!("fz-{label}-{}", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        let text = preview(&path);
        std::fs::remove_file(&path).unwrap();
        text
    }

    fn listing(label: &str, zip: &[u8]) -> String {
        preview_of(label, preview_zip, zip).unwrap()
    }

    /// A zip with one stored file of one byte: its raw name and flag bits.
    fn zip_with(name: &[u8], flags: u16) -> Vec<u8> {
        let mut common = Vec::new();
        for n in [20, flags, 0, 0, 0x21, 0, 0] {
            common.extend(n.to_le_bytes());
        }
        for n in [1u32, 1] {
            common.extend(n.to_le_bytes());
        }
        common.extend((name.len() as u16).to_le_bytes());
        common.extend(0u16.to_le_bytes());
        let mut zip = b"PK\x03\x04".to_vec();
        zip.extend(&common);
        zip.extend(name);
        zip.push(b'x');
        let start = zip.len() as u32;
        zip.extend(b"PK\x01\x02\x14\0");
        zip.extend(&common);
        zip.extend([0; 14]);
        zip.extend(name);
        let size = zip.len() as u32 - start;
        zip.extend(b"PK\x05\x06\0\0\0\0\x01\0\x01\0");
        zip.extend(size.to_le_bytes());
        zip.extend(start.to_le_bytes());
        zip.extend([0; 2]);
        zip
    }

    #[test]
    fn encrypted_zips_list_their_files() {
        let text = listing("locked", &zip_with(b"secret.txt", 1));
        assert!(text.ends_with("📄 secret.txt  (1 B)"), "{text}");
    }

    #[test]
    fn zips_are_listed_wherever_their_table_is() {
        let zip = zip_with(b"a.txt", 0);
        let (files, end) = zip.split_at(zip.len() - 22);
        let table = u64::from_le_bytes([end[16], end[17], end[18], end[19], 0, 0, 0, 0]);
        let listed = |label: &str, zip: &[u8]| {
            let text = listing(label, zip);
            assert!(text.contains("共 1 项"), "{label}: {text}");
            assert!(text.ends_with("📄 a.txt  (1 B)"), "{label}: {text}");
        };
        // Behind something else, and before a comment.
        let mut comment = zip.clone();
        *comment.last_chunk_mut().unwrap() = 300u16.to_le_bytes();
        comment.extend([b'c'; 300]);
        listed("behind", &[&[7; 1000][..], &comment].concat());

        // As large ones say it: the real numbers stand before the usual note.
        let mut large = b"PK\x06\x06\x2C\0\0\0\0\0\0\0\x2D\0\x2D\0\0\0\0\0\0\0\0\0".to_vec();
        for n in [1, 1, files.len() as u64 - table, table] {
            large.extend(n.to_le_bytes());
        }
        large.extend(b"PK\x06\x07\0\0\0\0");
        large.extend((files.len() as u64).to_le_bytes());
        large.extend(b"\x01\0\0\0PK\x05\x06\0\0\0\0");
        large.extend([0xFF; 12]);
        large.extend([0; 2]);
        let large = [files, &large].concat();
        listed("large", &large);
        listed("large-behind", &[&[7; 1000][..], &large].concat());

        let empty = listing("empty", &[&b"PK\x05\x06"[..], &[0; 18]].concat());
        assert!(empty.contains("共 0 项"), "{empty}");
        // The end of it never came.
        let cut = preview_of("cut", preview_zip, files).unwrap_err();
        assert_eq!(cut, DAMAGED);
    }

    #[test]
    fn zips_name_files_and_sizes_in_their_notes() {
        let mut crc = flate2::Crc::new();
        crc.update(b"____.bin");
        let name = "说明.bin".as_bytes();
        let mut notes = b"\x01\0\x08\0".to_vec();
        notes.extend((5u64 << 30).to_le_bytes());
        notes.extend(b"\x75\x70");
        notes.extend((name.len() as u16 + 5).to_le_bytes());
        notes.push(1);
        notes.extend(crc.sum().to_le_bytes());
        notes.extend(name);
        let mut entry = b"PK\x01\x02".to_vec();
        entry.resize(46, 0);
        entry[24..28].fill(0xFF);
        entry[28] = 8;
        entry[30] = notes.len() as u8;
        entry.extend(b"____.bin");
        entry.extend(notes);
        let found = zip_entry(&mut entry.as_slice()).unwrap();
        assert_eq!(found, (false, "说明.bin".to_string(), 5 << 30));
    }

    #[test]
    fn an_archive_that_cannot_be_read_says_why() {
        let crc = |bytes: &[u8]| {
            let mut crc = flate2::Crc::new();
            crc.update(bytes);
            crc.sum().to_le_bytes()
        };
        // A 7z whose list of files is itself packed with AES.
        let list =
            b"\x17\x06\0\x01\x09\x10\0\x07\x0B\x01\0\x01\x24\x06\xF1\x07\x01\x01\0\x0C\x10\0\0";
        let mut start = 16u64.to_le_bytes().to_vec();
        start.extend((list.len() as u64).to_le_bytes());
        start.extend(crc(list));
        let mut locked = b"7z\xBC\xAF\x27\x1C\0\x04".to_vec();
        locked.extend(crc(&start));
        locked.extend(&start);
        locked.extend([9; 16]);
        locked.extend(list);
        let error = preview_of("7z-locked", preview_7z, &locked).unwrap_err();
        assert!(error.contains("密码"), "{error}");

        let previews = [preview_zip, preview_7z, preview_rar, preview_tar];
        for (i, preview) in previews.into_iter().enumerate() {
            let error = preview_of(&format!("broken-{i}"), preview, b"not an archive").unwrap_err();
            assert_eq!(error, DAMAGED);
            let gone = std::env::temp_dir().join("fz-never-existed.zip");
            assert_eq!(preview(&gone).unwrap_err(), GONE);
        }
    }

    #[test]
    fn utf8_names_are_kept() {
        let text = listing("utf8", &zip_with("说明.txt".as_bytes(), 0x800));
        assert!(text.contains("📄 说明.txt"), "{text}");
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn gbk_names_are_readable() {
        let text = listing("gbk", &zip_with(b"\xCB\xB5\xC3\xF7.txt", 0));
        assert!(text.contains("📄 说明.txt"), "{text}");
    }

    /// One tar entry: its header, then its data up to the next full block.
    fn tar_entry(name: &[u8], kind: u8, data: &[u8]) -> Vec<u8> {
        let mut entry = vec![0; 512];
        entry[..name.len()].copy_from_slice(name);
        entry[124..135].copy_from_slice(format!("{:011o}", data.len()).as_bytes());
        entry[156] = kind;
        entry[257..263].copy_from_slice(b"ustar\0");
        entry[148..156].fill(b' ');
        let sum: u32 = entry.iter().map(|&b| u32::from(b)).sum();
        entry[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
        entry.extend(data);
        entry.resize(entry.len().next_multiple_of(512), 0);
        entry
    }

    /// A folder, and two files whose real names come in notes before them.
    fn tar() -> Vec<u8> {
        let long = "资料/".repeat(30) + "说明.txt";
        let record = |n: usize| format!("{n} path=项目/总结.txt\n");
        let pax = record(record(10).len());
        [
            tar_entry(b"src/", b'5', b""),
            tar_entry(b"././@LongLink", b'L', (long + "\0").as_bytes()),
            tar_entry(b"cut off", b'0', b"12345"),
            tar_entry(b"PaxHeaders/x", b'x', pax.as_bytes()),
            tar_entry(b"____", b'0', &[7; 3000]),
            vec![0; 1024],
        ]
        .concat()
    }

    #[test]
    fn tars_show_whole_names() {
        let text = preview_of("tar", preview_tar, &tar()).unwrap();
        assert!(text.contains("共 3 项"), "{text}");
        assert!(text.contains("📁 src\n"), "{text}");
        assert!(text.contains("资料/说明.txt  (5 B)"), "{text}");
        assert!(text.contains("📄 项目/总结.txt  (2.9 KB)"), "{text}");
        assert!(preview_of("no-tar", preview_tar, &[b'a'; 2000]).is_err());
    }

    #[test]
    fn packed_tars_list_their_files() {
        use std::io::Write;
        let gzip: Preview = |path| Ok(list_tar_gz_or_hint(path, 100));
        let gz = |bytes: &[u8]| {
            let mut gz = flate2::write::GzEncoder::new(Vec::new(), Default::default());
            gz.write_all(bytes).unwrap();
            gz.finish().unwrap()
        };
        let text = preview_of("tgz", gzip, &gz(&tar())).unwrap();
        assert!(text.contains("TAR.GZ 压缩包 · 共 3 项"), "{text}");
        let text = preview_of("log.gz", gzip, &gz(b"one line")).unwrap();
        assert!(text.contains("只有一个文件"), "{text}");
    }

    fn rar4_block(kind: u8, flags: u16, rest: &[u8]) -> Vec<u8> {
        let mut block = vec![0, 0, kind];
        block.extend(flags.to_le_bytes());
        block.extend((rest.len() as u16 + 7).to_le_bytes());
        block.extend(rest);
        block
    }

    fn rar4_file(flags: u16, name: &[u8], data: &[u8], size: u32) -> Vec<u8> {
        let mut rest = (data.len() as u32).to_le_bytes().to_vec();
        rest.extend(size.to_le_bytes());
        rest.extend([0; 11]);
        rest.extend((name.len() as u16).to_le_bytes());
        rest.extend([0; 4]);
        rest.extend(name);
        [rar4_block(0x74, 0x8000 | flags, &rest), data.to_vec()].concat()
    }

    #[test]
    fn old_rars_list_their_files() {
        // "report" copied from the plain name, 说明 in full, ".txt" as it is.
        let name = b"report\xCB\xB5\xC3\xF7.txt\0\0\xE8\x04\xF4\x8B\x0E\x66.\0txt";
        let rar = [
            b"Rar!\x1a\x07\x00".to_vec(),
            rar4_block(0x73, 0, &[0; 6]),
            rar4_file(0x200, name, b"packed", 2048),
            rar4_file(0xE0, b"docs", b"", 0),
            rar4_block(0x7B, 0x4000, b""),
        ]
        .concat();
        let text = preview_of("rar4", preview_rar, &rar).unwrap();
        assert!(text.contains("RAR 压缩包 · 共 2 项"), "{text}");
        assert!(
            text.contains("📁 docs\n📄 report说明.txt  (2.0 KB)"),
            "{text}"
        );

        let locked = [
            b"Rar!\x1a\x07\x00".to_vec(),
            rar4_block(0x73, 0x80, &[0; 6]),
            vec![9; 100],
        ]
        .concat();
        let error = preview_of("rar4-locked", preview_rar, &locked).unwrap_err();
        assert!(error.contains("密码"), "{error}");
    }

    #[test]
    fn archives_that_go_on_say_so() {
        let half = "文件不完整";
        // 5 files of one block, each behind its header, then the end marker.
        let mut tar: Vec<u8> = (0..5)
            .flat_map(|i| tar_entry(format!("{i}.txt").as_bytes(), b'0', b"text"))
            .collect();
        tar.resize(tar.len() + 1024, 0);
        let text = preview_of("tar-whole", preview_tar, &tar).unwrap();
        assert!(text.contains("共 5 项") && !text.contains(half), "{text}");
        // Within a header, and within a file.
        for (cut, files) in [(3 * 1024 + 100, 3), (4 * 1024 + 700, 5)] {
            let text = preview_of("tar-half", preview_tar, &tar[..cut]).unwrap();
            assert!(text.contains(&format!("至少 {files} 项")), "{text}");
            assert!(text.contains(half), "{text}");
        }

        let magic = b"Rar!\x1a\x07\x00";
        let rar = |part: u16| {
            let main = rar4_block(0x73, part, &[0; 6]);
            let file = rar4_file(0, b"a.txt", &[7; 100], 100);
            [&magic[..], &main, &file, &file].concat()
        };
        let text = |rar: &[u8]| preview_of("rar4-half", preview_rar, rar).unwrap();
        // Old ones have no end marker.
        let whole = text(&rar(0));
        assert!(
            whole.contains("共 2 项") && !whole.contains(half),
            "{whole}"
        );
        let len = rar(0).len();
        for (cut, files) in [(len - 1, 2), (len - 110, 1)] {
            let text = text(&rar(0)[..cut]);
            assert!(text.contains(&format!("至少 {files} 项")), "{text}");
            assert!(text.contains(half), "{text}");
        }
        let part = text(&rar(1));
        assert!(
            part.contains("至少 2 项") && part.contains("分卷"),
            "{part}"
        );
    }

    #[test]
    fn rars_list_their_files() {
        let block = |header: &[u8]| [&[0; 4], &[header.len() as u8][..], header].concat();
        let name = "说明.txt".as_bytes();
        let file = [
            // File with data: 3 bytes packed, 300 unpacked, time and checksum.
            &[2, 2, 3, 6, 0xAC, 0x02, 0][..],
            &[0; 8],
            &[0, 0, name.len() as u8],
            name,
        ]
        .concat();
        let magic = b"Rar!\x1a\x07\x01\x00";
        let rar = [
            &magic[..],
            &block(&[1, 0, 0]),
            &block(&file),
            b"abc",
            &block(&[2, 0, 1, 0, 0, 0, 0, 4, b'd', b'o', b'c', b's']),
            &block(&[5, 0, 0]),
        ]
        .concat();
        let text = preview_of("rar5", preview_rar, &rar).unwrap();
        assert!(text.contains("RAR 压缩包 · 共 2 项"), "{text}");
        assert!(text.contains("📁 docs\n📄 说明.txt  (300 B)"), "{text}");

        let locked = [&magic[..], &block(&[4, 0, 0, 0, 15]), &[9; 100]].concat();
        let error = preview_of("rar5-locked", preview_rar, &locked).unwrap_err();
        assert!(error.contains("密码"), "{error}");
    }
}
