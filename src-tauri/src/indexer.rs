use pinyin::ToPinyin;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use tauri::Manager;
use tauri::{AppHandle, Emitter};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct AppItem {
    pub name: String,
    pub path: String,
    pub target: String,
    pub pinyin_initials: String,
    pub pinyin_full: String,
    pub icon_path: String,
}

/// A Start Menu shortcut as found on disk.
struct Shortcut {
    name: String,
    path: String,
    target: String,
    arguments: String,
}

pub fn get_pinyin(text: &str) -> (String, String) {
    let mut initials = String::with_capacity(text.len());
    let mut full = String::with_capacity(text.len());
    for c in text.chars() {
        if let Some(py) = c.to_pinyin() {
            let plain = py.plain();
            if let Some(first_char) = plain.chars().next() {
                initials.push(first_char);
            }
            full.push_str(plain);
        } else {
            let lower = c.to_ascii_lowercase();
            initials.push(lower);
            full.push(lower);
        }
    }
    (initials, full)
}
pub fn load_apps_cache(app_handle: &AppHandle) -> Option<Vec<AppItem>> {
    let cache_dir = app_handle.path().app_cache_dir().ok()?;
    let cache_path = cache_dir.join("apps_cache.json");
    serde_json::from_slice(&fs::read(cache_path).ok()?).ok()
}

pub fn save_apps_cache(app_handle: &AppHandle, apps: &[AppItem]) -> Result<(), String> {
    let cache_dir = app_handle
        .path()
        .app_cache_dir()
        .map_err(|e| e.to_string())?;
    fs::create_dir_all(&cache_dir).map_err(|e| e.to_string())?;
    let cache_path = cache_dir.join("apps_cache.json");
    // Refreshes are serialized. Replace the last good cache only once complete.
    let tmp = cache_dir.join("apps_cache.json.tmp");
    let content = serde_json::to_vec(apps).map_err(|e| e.to_string())?;
    if let Err(e) = fs::write(&tmp, content).and_then(|_| fs::rename(&tmp, &cache_path)) {
        let _ = fs::remove_file(tmp);
        return Err(e.to_string());
    }
    Ok(())
}

fn shortcut_apps(shortcuts: Vec<Shortcut>, icons_dir: &Path) -> Vec<AppItem> {
    let mut apps = Vec::with_capacity(shortcuts.len());
    let mut seen = HashSet::new();
    for item in shortcuts {
        let name = item.name.to_lowercase();
        if name.trim().is_empty()
            || ["uninstall", "卸载", "help", "帮助"]
                .iter()
                .any(|word| name.contains(word))
        {
            continue;
        }
        // Different PWA arguments may point to the very same browser executable.
        let key = (item.target.to_lowercase(), item.arguments.to_lowercase());
        if seen.insert(key) {
            apps.push(make_app_item(item.name, item.path, item.target, icons_dir));
        }
    }
    apps
}

/// Every visible .lnk below `dir`: a folder's own shortcuts first, then its
/// sub-folders. The depth limit only stops links that lead back up.
fn find_shortcuts(dir: &Path, depth_left: usize, found: &mut Vec<PathBuf>) -> std::io::Result<()> {
    let mut subdirs = Vec::new();
    for entry in fs::read_dir(dir)?.flatten() {
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::fs::MetadataExt;
            if entry
                .metadata()
                .is_ok_and(|m| m.file_attributes() & 0x2 != 0)
            {
                continue;
            }
        }
        let path = entry.path();
        // Follows links, unlike the entry's own type.
        let is_dir = match entry.file_type() {
            Ok(t) if t.is_symlink() => path.is_dir(),
            Ok(t) => t.is_dir(),
            Err(_) => continue,
        };
        if is_dir {
            subdirs.push(path);
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
        {
            found.push(path);
        }
    }
    if depth_left > 0 {
        for sub in subdirs {
            // An unreadable sub-folder does not hide the others.
            let _ = find_shortcuts(&sub, depth_left - 1, found);
        }
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn read_shortcuts(files: &[PathBuf]) -> Result<Vec<Shortcut>, String> {
    let mut reader = crate::shell::ShortcutReader::new().map_err(|e| e.to_string())?;
    Ok(files
        .iter()
        .map(|file| {
            // Shortcuts to shell items (or unreadable ones) have no target
            // file; the shell opens the .lnk itself.
            let (target, arguments) = reader.read(file).unwrap_or_default();
            let path = file.to_string_lossy().into_owned();
            Shortcut {
                name: file
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                target: if target.is_empty() {
                    path.clone()
                } else {
                    target
                },
                path,
                arguments,
            }
        })
        .collect())
}

#[cfg(not(target_os = "windows"))]
fn read_shortcuts(_files: &[PathBuf]) -> Result<Vec<Shortcut>, String> {
    Ok(Vec::new())
}

pub fn scan_start_menu(app_handle: &AppHandle) -> Result<Vec<AppItem>, String> {
    const PROGRAMS: &str = "Microsoft\\Windows\\Start Menu\\Programs";
    let common = std::env::var_os("ProgramData").unwrap_or_else(|| "C:\\ProgramData".into());
    let mut roots = vec![PathBuf::from(common).join(PROGRAMS)];
    if let Some(user) = std::env::var_os("APPDATA") {
        roots.push(PathBuf::from(user).join(PROGRAMS));
    }

    let mut files = Vec::new();
    let mut readable = false;
    for root in &roots {
        match find_shortcuts(root, 12, &mut files) {
            Ok(()) => readable = true,
            Err(e) => eprintln!("[FromZero] Start Menu folder skipped: {e}"),
        }
    }
    if !readable {
        return Err("Start Menu scan failed: no readable folder".to_string());
    }
    let shortcuts = read_shortcuts(&files).map_err(|e| format!("Start Menu scan failed: {e}"))?;
    let icons_dir = app_handle
        .path()
        .app_cache_dir()
        .map_err(|e| e.to_string())?
        .join("icons");
    let _ = fs::create_dir_all(&icons_dir);
    Ok(shortcut_apps(shortcuts, &icons_dir))
}

fn get_path_hash(input: &str) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in input.bytes() {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// Build an AppItem, deriving the cached icon path from `path` (its FNV hash)
/// and pinyin keys from `name`. Shared by every scan source. `icons_dir` must
/// already exist.
fn make_app_item(name: String, path: String, target: String, icons_dir: &Path) -> AppItem {
    let icon_path = icons_dir
        .join(format!("{:x}.png", get_path_hash(&path)))
        .to_string_lossy()
        .into_owned();
    let (initials, full) = get_pinyin(&name);
    AppItem {
        name,
        path,
        target,
        pinyin_initials: initials,
        pinyin_full: full,
        icon_path,
    }
}

// =============================================
// Automatic app discovery (portable apps / games on secondary drives)
// =============================================

/// Installer / maintenance executable names, matched on whole path segments
/// (the stem split on non-alphanumerics) so real titles that merely *contain*
/// these letters — "Terror", "Dispatch", "SettingSun" — are never dropped.
fn is_noise_exe(stem_lower: &str) -> bool {
    const EXACT: &[&str] = &[
        "setup",
        "install",
        "installer",
        "uninstall",
        "uninstaller",
        "update",
        "updater",
        "upgrade",
        "patch",
        "patcher",
        "repair",
        "cleanup",
        "config",
        "settings",
        "prefs",
        "redist",
        "vcredist",
        "prereq",
        "prereqs",
        "helper",
        "activate",
        "register",
        "report",
        "readme",
        "manual",
        "crashreporter",
        "crashhandler",
        "crashpad",
        "service",
        "daemon",
    ];
    const PREFIX: &[&str] = &["unins", "vcredist", "vc_redist", "dxsetup", "dxwebsetup"];
    stem_lower.split(|c: char| !c.is_alphanumeric()).any(|seg| {
        !seg.is_empty() && (EXACT.contains(&seg) || PREFIX.iter().any(|p| seg.starts_with(p)))
    })
}

/// Fixed Windows system / metadata folders that never hold user apps. This is
/// OS-level knowledge, not a third-party denylist — no product names here.
fn is_system_dir(name_lower: &str) -> bool {
    const SYS: &[&str] = &[
        "windows",
        "program files",
        "program files (x86)",
        "programdata",
        "$recycle.bin",
        "system volume information",
        "recovery",
        "perflogs",
        "msocache",
        "appdata",
        "$windows.~bt",
        "$windows.~ws",
        "node_modules",
        ".git",
        ".svn",
        "__pycache__",
    ];
    SYS.contains(&name_lower)
}

struct ExeCandidate {
    stem: String,
    size: u64,
    path: PathBuf,
}

fn entry_is_hidden(entry: &std::fs::DirEntry) -> bool {
    let name = entry.file_name();
    let name = name.to_string_lossy();
    if name.starts_with('.') || name.starts_with('$') {
        return true;
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::MetadataExt;
        if let Ok(md) = entry.metadata() {
            // FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM | FILE_ATTRIBUTE_REPARSE_POINT
            if md.file_attributes() & (0x2 | 0x4 | 0x400) != 0 {
                return true;
            }
        }
    }
    false
}

/// Generic container folder names that aren't the app's own title — when the
/// application unit sits in one of these, the name comes from its parent.
fn is_generic_container(name_lower: &str) -> bool {
    const GENERIC: &[&str] = &[
        "bin", "bin64", "bin32", "system", "system32", "system64", "x64", "x86", "win32", "win64",
        "game", "games", "app", "release", "data", "program",
    ];
    GENERIC.contains(&name_lower)
}

/// Display name for an application unit folder: the folder name, unless it is a
/// generic container (bin/x64/…), in which case climb to the nearest real title
/// folder — but never above the configured scan root.
fn app_name_for(dir: &Path, root: &Path) -> String {
    let mut cur = dir;
    loop {
        let name = cur
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if cur != root && is_generic_container(&name.to_lowercase()) {
            if let Some(parent) = cur.parent() {
                cur = parent;
                continue;
            }
        }
        return if name.is_empty() {
            dir.to_string_lossy().to_string()
        } else {
            name
        };
    }
}

/// Pick the main executable among several in one application folder using only
/// generic signals: launcher-style names, a name matching the folder, then the
/// largest binary (the primary program is almost always the biggest file).
fn pick_main_exe(group: &[&ExeCandidate], app_name: &str) -> usize {
    // Cross-language launcher naming conventions (EN / zh / ja) — generic, not
    // tied to any specific program.
    const LAUNCH_HINTS: &[&str] = &[
        "launch",
        "start",
        "play",
        "run",
        "game",
        "启动",
        "开始",
        "游戏",
        "起動",
        "ゲーム",
    ];
    let app_lower = app_name.to_lowercase();
    let mut best = 0usize;
    let mut best_score = i64::MIN;
    for (i, c) in group.iter().enumerate() {
        let stem_lower = c.stem.to_lowercase();
        let mut score: i64 = 0;
        if LAUNCH_HINTS.iter().any(|h| stem_lower.contains(h)) {
            score += 1_000_000;
        }
        if !app_lower.is_empty()
            && (stem_lower.contains(&app_lower) || app_lower.contains(&stem_lower))
        {
            score += 500_000;
        }
        // Size in MB (capped) as the tiebreak — main binaries dominate.
        score += (c.size / (1024 * 1024)).min(400_000) as i64;
        if score > best_score {
            best_score = score;
            best = i;
        }
    }
    best
}

/// Local secondary drives only. Explicit file search also visits removable
/// storage and RAM disks, while automatic application discovery only visits
/// fixed disks. Network and optical drives are never scanned.
#[cfg(target_os = "windows")]
pub fn secondary_drives(include_removable: bool) -> Vec<String> {
    let system_drive = std::env::var("SystemDrive")
        .unwrap_or_else(|_| "C:".to_string())
        .to_uppercase();
    let mask = unsafe { winapi::um::fileapi::GetLogicalDrives() };
    let mut roots = Vec::new();
    for i in 0..26u32 {
        if mask & (1 << i) == 0 {
            continue;
        }
        let letter = (b'A' + i as u8) as char;
        let prefix = format!("{}:", letter);
        if prefix.eq_ignore_ascii_case(&system_drive) || (include_removable && i < 2) {
            continue;
        }
        let root = format!("{}:\\", letter);
        if let Ok(c) = std::ffi::CString::new(root.clone()) {
            // DRIVE_REMOVABLE == 2, DRIVE_FIXED == 3, DRIVE_RAMDISK == 6
            let dtype = unsafe { winapi::um::fileapi::GetDriveTypeA(c.as_ptr()) };
            if dtype == 3 || (include_removable && matches!(dtype, 2 | 6)) {
                roots.push(root);
            }
        }
    }
    roots
}

#[cfg(not(target_os = "windows"))]
pub fn secondary_drives(_include_removable: bool) -> Vec<String> {
    Vec::new()
}

/// Mutable state shared across one full discovery scan: accumulated apps, a
/// path-dedup set, the icon cache dir, and a hard work budget (visited-entry
/// count + wall-clock deadline) so an exe-less tree — e.g. a huge media cache —
/// can never stall the background scan.
struct ScanState<'a> {
    icons_dir: &'a Path,
    apps: Vec<AppItem>,
    seen: HashSet<String>,
    budget: u32,
    deadline: std::time::Instant,
}

impl<'a> ScanState<'a> {
    fn new(icons_dir: &'a Path, seen: HashSet<String>) -> Self {
        Self {
            icons_dir,
            apps: Vec::new(),
            seen,
            // Safety valve only: high enough that a normal multi-drive scan
            // always finishes, low enough to bound a truly pathological tree
            // (millions of files). Must NOT truncate real drives — doing so
            // silently drops whatever sorts last (e.g. an "E:\yuzusoft" folder).
            budget: 3_000_000,
            deadline: std::time::Instant::now() + std::time::Duration::from_secs(120),
        }
    }

    fn out_of_budget(&self) -> bool {
        self.apps.len() >= 2000 || self.budget == 0 || std::time::Instant::now() >= self.deadline
    }

    /// Add one app entry, deduped by chosen exe path (case-insensitive).
    fn push_app(&mut self, name: String, exe_path: &Path) {
        let path_str = exe_path.to_string_lossy().to_string();
        if !self.seen.insert(path_str.to_lowercase()) {
            return;
        }
        self.apps.push(make_app_item(
            name,
            path_str.clone(),
            path_str,
            self.icons_dir,
        ));
    }

    /// Classify a directory: a folder that *directly* contains a launchable exe
    /// IS one application (emit one entry, stop descending); otherwise it is a
    /// container, so recurse into its sub-folders. Self-adapts to any nesting
    /// depth. System folders and installer/updater exes are skipped throughout.
    fn detect(&mut self, dir: &Path, depth: usize, root: &Path) {
        const MAX_DEPTH: usize = 6;
        if self.out_of_budget() {
            return;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };

        let mut direct_exes: Vec<ExeCandidate> = Vec::new();
        let mut subdirs: Vec<PathBuf> = Vec::new();

        for entry in entries.flatten() {
            if self.budget == 0 || (self.budget % 256 == 0 && self.out_of_budget()) {
                return;
            }
            self.budget -= 1;
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            // Most entries are neither directories nor executables. Discard them
            // before checking attributes or constructing the complete path.
            let is_exe = file_type.is_file()
                && Path::new(&entry.file_name())
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("exe"));
            if !file_type.is_dir() && !is_exe {
                continue;
            }
            if entry_is_hidden(&entry) {
                continue;
            }
            if file_type.is_dir() {
                let dname = entry.file_name().to_string_lossy().to_lowercase();
                if !is_system_dir(&dname) {
                    subdirs.push(entry.path());
                }
            } else {
                let path = entry.path();
                let stem = path
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                if stem.is_empty() || is_noise_exe(&stem.to_lowercase()) {
                    continue;
                }
                let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                direct_exes.push(ExeCandidate { stem, size, path });
            }
        }

        if !direct_exes.is_empty() {
            let name = app_name_for(dir, root);
            let refs: Vec<&ExeCandidate> = direct_exes.iter().collect();
            let idx = pick_main_exe(&refs, &name);
            self.push_app(name, &direct_exes[idx].path);
            return;
        }

        if depth < MAX_DEPTH {
            for sub in subdirs {
                if self.out_of_budget() {
                    break;
                }
                self.detect(&sub, depth + 1, root);
            }
        }
    }

    /// Auto-discover apps on secondary drives: every non-system top-level folder
    /// on each fixed drive is walked as its own library root.
    fn auto_scan(&mut self) {
        for root in secondary_drives(false) {
            if self.out_of_budget() {
                break;
            }
            let Ok(entries) = fs::read_dir(&root) else {
                continue;
            };
            for entry in entries.flatten() {
                if self.out_of_budget() {
                    break;
                }
                if entry_is_hidden(&entry) {
                    continue;
                }
                if !entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                    continue;
                }
                let dname = entry.file_name().to_string_lossy().to_lowercase();
                if is_system_dir(&dname) {
                    continue;
                }
                let sub = entry.path();
                self.detect(&sub, 0, &sub);
            }
        }
    }

    /// Walk each user-configured library path — a supplement to the auto scan
    /// (e.g. a folder on the system drive, or a non-standard location).
    fn scan_dirs(&mut self, dirs: &[String]) {
        for root in dirs {
            if self.out_of_budget() {
                break;
            }
            let root = root.trim();
            if root.is_empty() {
                continue;
            }
            let root_path = Path::new(root);
            if !root_path.is_dir() {
                eprintln!("[FromZero] Custom app dir not found, skipping: {}", root);
                continue;
            }
            self.detect(root_path, 0, root_path);
        }
    }
}

/// Append portable applications to an already resolved Start Menu.
pub fn scan_libraries(app_handle: &AppHandle, apps: &mut Vec<AppItem>) {
    let Ok(cache_dir) = app_handle.path().app_cache_dir() else {
        return;
    };
    let icons_dir = cache_dir.join("icons");
    let _ = fs::create_dir_all(&icons_dir);

    // Seed dedup with Start Menu targets so a game already pinned there isn't
    // duplicated by the drive walk.
    let seen: HashSet<String> = apps.iter().map(|a| a.target.to_lowercase()).collect();
    let mut state = ScanState::new(&icons_dir, seen);

    state.auto_scan();

    let settings = crate::settings::load_settings(app_handle);
    if !settings.custom_app_dirs.is_empty() {
        state.scan_dirs(&settings.custom_app_dirs);
    }

    apps.extend(state.apps);
}

struct IconExtractionItem {
    target: String,
    icon_path: String,
    path: String,
}

/// Icons that are not cached yet. Recently used apps come first, because the
/// home page is already showing them.
fn missing_icons(apps: &[AppItem], recent: &[String]) -> Vec<IconExtractionItem> {
    let mut items: Vec<_> = apps
        .iter()
        // Only files have an icon to extract .
        .filter(|app| !Path::new(&app.icon_path).exists() && Path::new(&app.target).is_file())
        .map(|app| IconExtractionItem {
            target: app.target.clone(),
            icon_path: app.icon_path.clone(),
            path: app.path.clone(),
        })
        .collect();
    items.sort_by_key(|item| !recent.contains(&item.path));
    items
}

/// Extracts the missing icons of `apps[start..]` on a thread of its own; the
/// page swaps in each one as soon as its file is written.
pub fn trigger_icon_extraction(app_handle: AppHandle, apps: Arc<[AppItem]>, start: usize) {
    thread::spawn(move || {
        let recent = crate::settings::load_settings(&app_handle).recent_apps;
        #[cfg(target_os = "windows")]
        let com = crate::shell::ComApartment::enter();
        for item in missing_icons(apps.get(start..).unwrap_or_default(), &recent) {
            #[cfg(target_os = "windows")]
            match crate::shell::save_icon(&com, Path::new(&item.target), Path::new(&item.icon_path))
            {
                Ok(()) => {
                    let _ = app_handle.emit("icon-ready", &item.path);
                }
                Err(e) => eprintln!("[FromZero] No icon for {}: {e}", item.target),
            }
            #[cfg(not(target_os = "windows"))]
            let _ = &item;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_icons_skips_cached_and_dead_apps_and_puts_recent_first() {
        let dir = std::env::temp_dir().join(format!("fz-icons-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = |name: &str| {
            let path = dir.join(name);
            fs::write(&path, b"x").unwrap();
            path.to_string_lossy().into_owned()
        };
        let exe = file("app.exe");
        let mut apps: Vec<AppItem> = ["a", "cached", "b", "dead", "folder", "c"]
            .iter()
            .map(|name| make_app_item(name.to_string(), name.to_string(), exe.clone(), &dir))
            .collect();
        apps[1].icon_path = file("cached.png");
        apps[3].target = dir.join("gone.exe").to_string_lossy().into_owned();
        apps[4].target = dir.to_string_lossy().into_owned();

        let recent = ["c".to_string(), "not installed".to_string()];
        let paths: Vec<_> = missing_icons(&apps, &recent)
            .into_iter()
            .map(|item| item.path)
            .collect();
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(paths, ["c", "a", "b"]);
    }

    #[test]
    fn shortcuts_keep_distinct_arguments_and_filter_noise() {
        let shortcut = |name: &str, path: &str, target: &str, arguments: &str| Shortcut {
            name: name.into(),
            path: path.into(),
            target: target.into(),
            arguments: arguments.into(),
        };
        let apps = shortcut_apps(
            vec![
                shortcut("微信", "a", "browser", "--app=1"),
                shortcut("Duplicate", "b", "BROWSER", "--app=1"),
                shortcut("App2", "c", "browser", "--app=2"),
                shortcut("Uninstall", "d", "remove", ""),
                shortcut(" ", "e", "blank", ""),
            ],
            Path::new("icons"),
        );
        assert_eq!(
            apps.iter().map(|a| a.path.as_str()).collect::<Vec<_>>(),
            ["a", "c"]
        );
        assert_eq!(apps[0].pinyin_initials, "wx");
    }

    #[test]
    fn shortcuts_are_found_in_nested_folders_after_the_parent() {
        let dir = std::env::temp_dir().join(format!("fz-menu-{}", std::process::id()));
        fs::create_dir_all(dir.join("a/b")).unwrap();
        for file in ["a/b/deep.lnk", "a/one.LNK", "z.lnk", "a/readme.txt"] {
            fs::write(dir.join(file), b"").unwrap();
        }
        let mut found = Vec::new();
        find_shortcuts(&dir, 12, &mut found).unwrap();
        assert!(find_shortcuts(&dir.join("missing"), 12, &mut found).is_err());
        fs::remove_dir_all(&dir).unwrap();
        let names: Vec<_> = found
            .iter()
            .map(|p| p.file_name().unwrap().to_str().unwrap())
            .collect();
        assert_eq!(names, ["z.lnk", "one.LNK", "deep.lnk"]);
    }

    #[test]
    fn test_get_pinyin_chinese() {
        let (initials, full) = get_pinyin("微信");
        assert_eq!(initials, "wx");
        assert_eq!(full, "weixin");
    }

    #[test]
    fn test_get_pinyin_english() {
        let (initials, full) = get_pinyin("Chrome");
        assert_eq!(initials, "chrome");
        assert_eq!(full, "chrome");
    }

    #[test]
    fn test_get_pinyin_mixed() {
        let (initials, full) = get_pinyin("微信WeChat");
        assert_eq!(initials, "wxwechat");
        assert_eq!(full, "weixinwechat");
    }

    #[test]
    fn test_get_pinyin_empty() {
        let (initials, full) = get_pinyin("");
        assert_eq!(initials, "");
        assert_eq!(full, "");
    }

    #[test]
    fn test_get_path_hash_deterministic() {
        let hash1 = get_path_hash("C:\\Program Files\\App\\app.exe");
        let hash2 = get_path_hash("C:\\Program Files\\App\\app.exe");
        assert_eq!(hash1, hash2);
    }

    #[test]
    fn test_get_path_hash_different_inputs() {
        let hash1 = get_path_hash("C:\\App1\\app.exe");
        let hash2 = get_path_hash("C:\\App2\\app.exe");
        assert_ne!(hash1, hash2);
    }

    #[test]
    fn test_get_path_hash_empty() {
        let hash = get_path_hash("");
        // FNV offset basis
        assert_eq!(hash, 0xcbf29ce484222325);
    }

    #[test]
    fn test_is_noise_exe_filters_aux_tools() {
        assert!(is_noise_exe("unins000"));
        assert!(is_noise_exe("setup"));
        assert!(is_noise_exe("vcredist_x64"));
        assert!(is_noise_exe("dxwebsetup"));
        assert!(is_noise_exe("crashreporter"));
        assert!(is_noise_exe("config"));
        assert!(is_noise_exe("game_uninstall"));
    }

    #[test]
    fn test_is_noise_exe_keeps_real_programs() {
        assert!(!is_noise_exe("siglusengine"));
        assert!(!is_noise_exe("photoshop"));
        assert!(!is_noise_exe("maingame"));
        assert!(!is_noise_exe("launcher"));
        // Segment matching must NOT drop titles that merely contain a token.
        assert!(!is_noise_exe("terror")); // contains "error"
        assert!(!is_noise_exe("dispatch")); // contains "patch"
        assert!(!is_noise_exe("reinstall")); // contains "install"
        assert!(!is_noise_exe("settingsun")); // contains "setting"
    }

    #[test]
    fn test_is_system_dir() {
        assert!(is_system_dir("windows"));
        assert!(is_system_dir("program files"));
        assert!(is_system_dir("$recycle.bin"));
        // Not a denylist of products — normal app/game folders pass through.
        assert!(!is_system_dir("9-nine"));
        assert!(!is_system_dir("steam"));
        assert!(!is_system_dir("photoshop"));
    }

    #[test]
    fn test_app_name_for() {
        let root = Path::new(r"E:\yuzusoft");
        // Real title folder used verbatim (publisher/game layout).
        assert_eq!(
            app_name_for(Path::new(r"E:\yuzusoft\RIDDLE JOKER"), root),
            "RIDDLE JOKER"
        );
        // Generic container -> use the parent (game) folder name.
        assert_eq!(
            app_name_for(Path::new(r"E:\yuzusoft\SomeGame\bin"), root),
            "SomeGame"
        );
        // Nested generic containers -> climb until a real title folder.
        assert_eq!(
            app_name_for(Path::new(r"E:\yuzusoft\SomeGame\game\bin"), root),
            "SomeGame"
        );
        // The scan root itself keeps its own name (never climbs above root).
        assert_eq!(app_name_for(root, root), "yuzusoft");
    }

    #[test]
    fn test_pick_main_exe_generic_signals() {
        let mk = |stem: &str, size: u64| ExeCandidate {
            stem: stem.to_string(),
            size,
            path: PathBuf::from(format!(r"E:\lib\g\{}.exe", stem)),
        };
        // Launcher-style name wins even against a larger engine binary.
        let a = [mk("nine_kokoiro", 50 * 1024 * 1024), mk("启动游戏", 1024)];
        let ar: Vec<&ExeCandidate> = a.iter().collect();
        assert_eq!(pick_main_exe(&ar, "9-nine"), 1);

        // No hint and no name match -> largest binary wins.
        let b = [mk("tool", 1024), mk("bigapp", 90 * 1024 * 1024)];
        let br: Vec<&ExeCandidate> = b.iter().collect();
        assert_eq!(pick_main_exe(&br, "SomeApp"), 1);

        // Name matching the app folder wins over a bigger unrelated binary.
        let c = [
            mk("helper2", 80 * 1024 * 1024),
            mk("PhotoShop", 5 * 1024 * 1024),
        ];
        let cr: Vec<&ExeCandidate> = c.iter().collect();
        assert_eq!(pick_main_exe(&cr, "PhotoShop"), 1);
    }
}
