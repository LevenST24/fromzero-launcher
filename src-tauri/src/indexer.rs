use crate::libraries::{self, Game};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};
use tauri::Manager;
use tauri::{AppHandle, Emitter};
#[cfg(target_os = "windows")]
use windows::Win32::System::WindowsProgramming::{
    DRIVE_FIXED, DRIVE_NO_ROOT_DIR, DRIVE_RAMDISK, DRIVE_REMOTE, DRIVE_REMOVABLE, DRIVE_UNKNOWN,
};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct AppItem {
    pub name: String,
    /// The program's own name, such as "cmd" for 命令提示符. Empty if the
    /// shortcut has it do something else than just start.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub program: String,
    /// What to open: a file, or PACKAGED and the id of a packaged app.
    pub path: String,
    /// The program behind a shortcut; shown under the name.
    pub target: String,
    pub icon_path: String,
}

impl AppItem {
    /// The file name of the shortcut where Windows shows another one: "Command
    /// Prompt" for 命令提示符.
    pub fn file_name(&self) -> Option<&str> {
        let (stem, extension) = self.path.rsplit(['\\', '/']).next()?.rsplit_once('.')?;
        (extension.eq_ignore_ascii_case("lnk") && stem != self.name).then_some(stem)
    }
}

/// Opens packaged apps (Microsoft Store and many of Windows' own) by id.
const PACKAGED: &str = "shell:AppsFolder\\";

pub fn is_packaged(path: &str) -> bool {
    path.starts_with(PACKAGED)
}

/// A Start Menu shortcut as found on disk.
struct Shortcut {
    name: String,
    path: String,
    target: String,
    arguments: String,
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
    write_cache(&cache_dir, "apps_cache.json", apps)
}

fn write_cache(
    cache_dir: &Path,
    name: &str,
    content: &(impl Serialize + ?Sized),
) -> Result<(), String> {
    fs::create_dir_all(cache_dir).map_err(|e| e.to_string())?;
    let cache_path = cache_dir.join(name);
    // Refreshes are serialized. Replace the last good cache only once complete.
    let tmp = cache_dir.join(format!("{name}.tmp"));
    let content = serde_json::to_vec(content).map_err(|e| e.to_string())?;
    if let Err(e) = fs::write(&tmp, content).and_then(|_| fs::rename(&tmp, &cache_path)) {
        let _ = fs::remove_file(tmp);
        return Err(e.to_string());
    }
    Ok(())
}

/// Whether a shortcut only came along with a program, to uninstall it or for its
/// help. "Geek Uninstaller" and "Phone Helper" are programs themselves.
fn removes_or_explains(shortcut: &Shortcut) -> bool {
    let name = shortcut.name.to_lowercase();
    if ["卸载", "帮助"].iter().any(|word| name.contains(word)) {
        return true;
    }
    name.split(|c: char| !c.is_ascii_alphanumeric())
        .any(|word| match word {
            // Such a program does not remove itself: that is unins000.exe,
            // uninstall.exe or a program told so by its arguments.
            _ if word.ends_with("uninstaller") => {
                let program = program_name("", &shortcut.target).to_lowercase();
                program.is_empty() || program.starts_with("unins") || !shortcut.arguments.is_empty()
            }
            // "UninstallApp" and "OnlineHelp", too.
            _ => word.starts_with("uninstall") || word.ends_with("help"),
        })
}

fn in_start_menu(shortcut: &Shortcut) -> bool {
    shortcut.path.contains("\\Start Menu\\")
}

/// Chrome and Edge write into their shortcuts where each of them is, which would
/// tell the one on the desktop from the one in the Start Menu.
fn without_place(arguments: &str) -> String {
    const PLACE: &str = "--source-shortcut-location=";
    let words = arguments.split(' ').filter(|word| !word.starts_with(PLACE));
    words.collect::<Vec<_>>().join(" ").trim().to_string()
}

fn shortcut_apps(shortcuts: Vec<Shortcut>, icons_dir: &Path) -> Vec<AppItem> {
    let mut apps = Vec::with_capacity(shortcuts.len());
    let mut seen = HashSet::new();
    // How many shortcuts of the Start Menu a program has. With only one, that is
    // the program itself, whatever it is told ("taskmgr.exe /7"), unless it is a
    // file to open or a web app that the program shows.
    let mut start_menu = HashMap::new();
    for item in shortcuts.iter().filter(|s| in_start_menu(s)) {
        *start_menu.entry(item.target.to_lowercase()).or_insert(0) += 1;
    }
    for item in shortcuts {
        if item.name.trim().is_empty() || removes_or_explains(&item) {
            continue;
        }
        // Different PWA arguments may point to the very same browser executable.
        // The target of a .url file is that file; what it opens is its link.
        let target = if is_url_file(Path::new(&item.path)) {
            String::new()
        } else {
            item.target.to_lowercase()
        };
        let arguments = without_place(&item.arguments).to_lowercase();
        let own_name = arguments.is_empty()
            || (start_menu.get(&target) == Some(&1)
                && in_start_menu(&item)
                && !arguments.contains(['.', '\\'])
                && !arguments.contains("--app-id="));
        let key = (target, arguments);
        if seen.insert(key) {
            let mut app = make_app_item(item.name, item.path, item.target, icons_dir);
            if !own_name {
                app.program.clear();
            }
            apps.push(app);
        }
    }
    apps
}

/// Every visible .lnk and .url below `dir`: a folder's own shortcuts first, then its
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
            .is_some_and(|e| e.eq_ignore_ascii_case("lnk") || e.eq_ignore_ascii_case("url"))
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

/// A shortcut on the desktop can lead to anything. Those to apps from the
/// Microsoft Store have no target file; these apps are listed anyway.
fn starts_program(shortcut: &Shortcut) -> bool {
    is_url_file(Path::new(&shortcut.path))
        || Path::new(&shortcut.target).extension().is_some_and(|e| {
            ["exe", "bat", "cmd"]
                .iter()
                .any(|kind| e.eq_ignore_ascii_case(kind))
        })
}

fn is_url_file(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("url"))
}

/// The value of `key` in a .url file, which is an ini file: Windows writes those
/// in the system's own encoding, GBK in China.
fn url_file_value(file: &Path, key: &str) -> Option<String> {
    let text = crate::preview::decode_text(&fs::read(file).ok()?, false)?;
    text.lines().find_map(|line| {
        let (name, value) = line.split_once('=')?;
        (name.trim().eq_ignore_ascii_case(key) && !value.trim().is_empty())
            .then(|| value.trim().to_string())
    })
}

/// Game stores start their games through links such as steam://rungameid/620.
/// Links to web pages ("Visit our website") are not apps.
fn url_shortcut(file: &Path) -> Option<Shortcut> {
    let url = url_file_value(file, "URL")?;
    let (scheme, _) = url.split_once(':')?;
    if ["http", "https", "file"]
        .iter()
        .any(|s| scheme.eq_ignore_ascii_case(s))
    {
        return None;
    }
    let path = file.to_string_lossy().into_owned();
    Some(Shortcut {
        name: without_shortcut_words(&file.file_stem()?.to_string_lossy()).to_string(),
        target: path.clone(),
        path,
        arguments: url,
    })
}

/// What Windows calls a new shortcut on the desktop, "tool.exe - 快捷方式", is
/// not how the program is called.
fn without_shortcut_words(stem: &str) -> &str {
    const WORDS: &[&str] = &[" - 快捷方式", " - Shortcut"];
    // "tool - 快捷方式 (2)"
    let first = stem.strip_suffix(')').and_then(|rest| {
        let (first, number) = rest.rsplit_once(" (")?;
        number.bytes().all(|b| b.is_ascii_digit()).then_some(first)
    });
    let strip = |name: &'_ str| {
        WORDS
            .iter()
            .find_map(|word| name.strip_suffix(word).map(str::len))
    };
    let Some(length) = strip(stem).or_else(|| first.and_then(strip)) else {
        return stem;
    };
    let name = &stem[..length];
    let program = Path::new(name)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("exe"));
    let name = if program { &name[..length - 4] } else { name };
    if name.trim().is_empty() {
        stem
    } else {
        name
    }
}

/// The file whose icon stands for `target`.
fn icon_file(target: &str) -> PathBuf {
    let file = PathBuf::from(target);
    if is_url_file(&file) {
        if let Some(icon) = url_file_value(&file, "IconFile").map(PathBuf::from) {
            if icon.is_file() {
                return icon;
            }
        }
    }
    file
}

#[cfg(target_os = "windows")]
fn read_shortcuts(files: &[PathBuf]) -> Result<Vec<Shortcut>, String> {
    let mut reader = crate::shell::ShortcutReader::new().map_err(|e| e.to_string())?;
    Ok(files
        .iter()
        .filter_map(|file| {
            if is_url_file(file) {
                return url_shortcut(file);
            }
            // Shortcuts to shell items (or unreadable ones) have no target
            // file; the shell opens the .lnk itself.
            let (target, arguments) = reader.read(file).unwrap_or_default();
            let path = file.to_string_lossy().into_owned();
            // Windows' own shortcuts have English file names in every language.
            let shown = file
                .with_file_name("desktop.ini")
                .exists()
                .then(|| reader.shown_name(file).ok())
                .flatten();
            let name = shown.unwrap_or_else(|| {
                let stem = file.file_stem().unwrap_or_default();
                stem.to_string_lossy().into_owned()
            });
            Some(Shortcut {
                name: without_shortcut_words(&name).to_string(),
                target: if target.is_empty() {
                    path.clone()
                } else {
                    target
                },
                path,
                arguments,
            })
        })
        .collect())
}

#[cfg(not(target_os = "windows"))]
fn read_shortcuts(_files: &[PathBuf]) -> Result<Vec<Shortcut>, String> {
    Ok(Vec::new())
}

const PROGRAMS: &str = "Microsoft\\Windows\\Start Menu\\Programs";

pub fn scan_start_menu(app_handle: &AppHandle) -> Result<Vec<AppItem>, String> {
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
    let mut shortcuts =
        read_shortcuts(&files).map_err(|e| format!("Start Menu scan failed: {e}"))?;

    // Portable programs and games often have a shortcut on the desktop only.
    // After the Start Menu's: of two to the same program the first one stays.
    let mut files = Vec::new();
    let public = std::env::var_os("PUBLIC").map(|dir| PathBuf::from(dir).join("Desktop"));
    for desktop in app_handle
        .path()
        .desktop_dir()
        .ok()
        .into_iter()
        .chain(public)
    {
        let _ = find_shortcuts(&desktop, 1, &mut files);
    }
    let on_desktop = read_shortcuts(&files).unwrap_or_default();
    shortcuts.extend(on_desktop.into_iter().filter(starts_program));

    let icons_dir = app_handle
        .path()
        .app_cache_dir()
        .map_err(|e| e.to_string())?
        .join("icons");
    let _ = fs::create_dir_all(&icons_dir);
    let mut apps = shortcut_apps(shortcuts, &icons_dir);
    #[cfg(target_os = "windows")]
    match crate::shell::packaged_apps() {
        Ok(packaged) => apps.extend(packaged.into_iter().map(|(name, id)| {
            let target = "Windows 应用".to_string();
            make_app_item(name, format!("{PACKAGED}{id}"), target, &icons_dir)
        })),
        Err(e) => eprintln!("[FromZero] No packaged apps: {e}"),
    }
    Ok(apps)
}

/// A shortcut on the desktop that has its program do something, such as start a
/// game in an emulator.
fn only_uses_program(app: &AppItem) -> bool {
    app.program.is_empty()
        && app.target.to_lowercase().ends_with(".exe")
        && !app.path.contains(PROGRAMS)
}

/// The programs that the shortcuts among `apps` stand for.
fn listed_programs(apps: &[AppItem]) -> HashSet<String> {
    apps.iter()
        .filter(|app| !only_uses_program(app))
        .map(|app| app.target.to_lowercase())
        .collect()
}

/// The games that the stores' own shortcuts among `apps` open.
fn shortcut_games(apps: &[AppItem]) -> HashSet<String> {
    apps.iter()
        .filter(|app| is_url_file(Path::new(&app.path)))
        .filter_map(|app| libraries::id(&url_file_value(Path::new(&app.path), "URL")?))
        .collect()
}

/// Adds the `games` that have no shortcut. The programs of all of them count as
/// `seen`, so that the drive walk does not list a game a second time.
fn add_games(
    apps: &mut Vec<AppItem>,
    games: Vec<Game>,
    seen: &mut HashSet<String>,
    icons_dir: &Path,
    consoles: &mut Consoles,
) {
    let with_shortcut = shortcut_games(apps);
    // Some games share a folder, like those of Half-Life 2.
    let mut programs = HashSet::new();
    for game in games {
        let mut state = ScanState::new(icons_dir, HashSet::new(), std::mem::take(consoles));
        let library = game.folder.parent().unwrap_or(&game.folder);
        state.detect(&game.folder, 0, library);
        *consoles = std::mem::take(&mut state.consoles);
        // Another one than the drive walk would take, perhaps.
        let program = game.program.map(|file| file.to_string_lossy().into_owned());
        state
            .seen
            .extend(program.iter().map(|file| file.to_lowercase()));
        let listed = libraries::id(&game.link).is_some_and(|id| with_shortcut.contains(&id))
            || !state.seen.is_disjoint(seen);
        if !listed {
            let folder = || game.folder.to_string_lossy().into_owned();
            let found = || state.apps.into_iter().next().map(|app| app.target);
            let target = program.or_else(found).unwrap_or_else(folder);
            apps.push(make_app_item(game.name, game.link, target, icons_dir));
        }
        programs.extend(state.seen);
    }
    seen.extend(programs);
}

/// After a new look at the Start Menu alone: the games and portable programs
/// found before, unless the Start Menu has them now.
pub fn keep_libraries(apps: &mut Vec<AppItem>, previous: &[AppItem]) {
    let known = listed_programs(apps);
    let with_shortcut = shortcut_games(apps);
    apps.extend(
        previous
            .iter()
            // Found by the drive walk: the program itself, not a shortcut.
            .filter(|a| {
                a.path == a.target && a.path.to_lowercase().ends_with(".exe")
                    || libraries::id(&a.path).is_some_and(|id| !with_shortcut.contains(&id))
            })
            .filter(|a| !known.contains(&a.target.to_lowercase()))
            .cloned(),
    );
}

/// A path without the numbers of a version: that of a new one is the same.
fn without_version(path: &str) -> String {
    let version = |c| matches!(c, '0'..='9' | '.' | '-' | '_' | ' ');
    path.to_lowercase().replace(version, "")
}

/// The path of the app that was listed as `old` before, if it has another one
/// now: a shortcut or a game's link has taken the place of the program itself,
/// or a new version is in a folder or has a shortcut of its own, as "Blender
/// 4.5.lnk" after "Blender 4.2.lnk", or another program of the same folder is
/// taken for its main one now.
pub fn moved_to<'a>(old: &str, apps: &'a [AppItem]) -> Option<&'a str> {
    if apps.iter().any(|app| app.path == old) {
        return None;
    }
    // The link of a store's game stands for the game.
    let stands_for = |app: &AppItem| !(app.path.ends_with(".lnk") && only_uses_program(app));
    let same_program = |app: &&AppItem| app.target.eq_ignore_ascii_case(old) && stands_for(app);
    if let Some(app) = apps.iter().find(same_program) {
        return Some(&app.path);
    }
    // The numbers of a link or a packaged app are no version.
    let is_file = |path: &str| path.get(1..3) == Some(":\\");
    if !is_file(old) || on_network(old) {
        return None;
    }
    let folder = |path: &str| {
        let (folder, name) = path.rsplit_once('\\')?;
        name.to_lowercase()
            .ends_with(".exe")
            .then(|| folder.to_lowercase())
    };
    if let Some(home) = folder(old) {
        let mut beside = apps
            .iter()
            .filter(|app| stands_for(app) && folder(&app.target).as_ref() == Some(&home));
        if let (Some(app), None) = (beside.next(), beside.next()) {
            return Some(&app.path);
        }
    }
    if Path::new(old).exists() {
        return None;
    }
    let name = without_version(old);
    let mut found = apps
        .iter()
        .filter(|app| is_file(&app.path) && without_version(&app.path) == name);
    let app = found.next()?;
    found.next().is_none().then_some(&app.path)
}

fn get_path_hash(input: &str) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in input.bytes() {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// "cmd" of "C:\\Windows\\System32\\cmd.exe", "WindowsCalculator" of a packaged
/// app's id "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App".
fn program_name<'a>(path: &'a str, target: &'a str) -> &'a str {
    if let Some(id) = path.strip_prefix(PACKAGED) {
        let package = id.split('_').next().unwrap_or_default();
        return package.rsplit('.').next().unwrap_or_default();
    }
    let file = target.rsplit(['\\', '/']).next().unwrap_or_default();
    match file.rsplit_once('.') {
        Some((stem, extension)) if extension.eq_ignore_ascii_case("exe") => stem,
        _ => "",
    }
}

/// One of Windows' DRIVE_ constants.
#[cfg(target_os = "windows")]
fn drive_type(letter: u8) -> u32 {
    use windows::{core::PCWSTR, Win32::Storage::FileSystem::GetDriveTypeW};
    let root = [letter, b':', b'\\', 0].map(u16::from);
    // SAFETY: `root` ends with a zero.
    unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) }
}

/// Whether the file is on another computer. Just asking about it takes many
/// seconds while that one is off.
pub fn on_network(path: &str) -> bool {
    match path.as_bytes() {
        [b'\\', b'\\', ..] => true,
        #[cfg(target_os = "windows")]
        [letter, b':', ..] => drive_type(*letter) == DRIVE_REMOTE,
        _ => false,
    }
}

/// Build an AppItem, deriving the cached icon path from `path` and from when
/// its files were changed: a new version may bring a new icon.
/// Shared by every scan source. `icons_dir` must already exist.
fn make_app_item(name: String, path: String, target: String, icons_dir: &Path) -> AppItem {
    let changed = |file: &str| fs::metadata(file).and_then(|m| m.modified()).ok();
    let version = (!is_packaged(&path)).then(|| {
        // The app list waits for this.
        let program = (!on_network(&target)).then(|| changed(&target));
        (changed(&path), program.flatten())
    });
    let icon_path = icons_dir
        .join(format!(
            "{:x}.png",
            get_path_hash(&format!("{path}{version:?}"))
        ))
        .to_string_lossy()
        .into_owned();
    AppItem {
        name,
        program: program_name(&path, &target).to_string(),
        path,
        target,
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
    const PREFIX: &[&str] = &[
        "unins",
        "vcredist",
        "vc_redist",
        "dxsetup",
        "dxwebsetup",
        "ueprereq",
    ];
    // UnityCrashHandler64, CrashReportClient, CrashSender1403.
    const CRASHED: &[&str] = &["crashhandler", "crashreport", "crashsender"];
    if CRASHED.iter().any(|part| stem_lower.contains(part)) {
        return true;
    }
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
    /// In nanoseconds since 1970.
    modified: Option<u64>,
    path: PathBuf,
}

/// Which programs run in a console window, as far as their headers have been
/// read. Virus scanners look through a program each time it is opened, which can
/// take seconds, so each is opened once.
#[derive(Default)]
struct Consoles {
    /// By path, with what the file was like then.
    known: HashMap<String, (ExeVersion, bool)>,
    /// Those of `known` that are still there, and the new ones.
    seen: HashMap<String, (ExeVersion, bool)>,
    /// Those that are still being opened.
    late: Vec<(String, ExeVersion, mpsc::Receiver<Option<bool>>)>,
    /// For opening programs. Once it is used up, the others count as programs
    /// with a window until a later scan gets to them.
    time_left: Duration,
}

/// Enough for a program that no virus scanner holds up. The answer about one
/// that takes longer is for the next scan.
const OPENING: Duration = Duration::from_millis(500);

type ExeVersion = (u64, Option<u64>);

const CONSOLES_FILE: &str = "console_programs.json";

impl Consoles {
    fn load(cache_dir: &Path) -> Self {
        let file = fs::read(cache_dir.join(CONSOLES_FILE)).ok();
        Self {
            known: file
                .and_then(|text| serde_json::from_slice(&text).ok())
                .unwrap_or_default(),
            seen: HashMap::new(),
            late: Vec::new(),
            time_left: Duration::from_secs(10),
        }
    }

    /// `whole`: every folder has been looked at, so what was not seen is gone.
    fn save(mut self, cache_dir: &Path, whole: bool) -> Result<(), String> {
        if !whole {
            for (path, entry) in &self.known {
                self.seen.entry(path.clone()).or_insert(*entry);
            }
        }
        if !self.late.is_empty() {
            let cache_dir = cache_dir.to_path_buf();
            thread::spawn(move || {
                if let Err(error) = self.save_late(&cache_dir) {
                    eprintln!("[FromZero] Failed to save console programs: {error}");
                }
            });
            return Ok(());
        }
        self.write(cache_dir)
    }

    /// What is known by now, and once more when the last program has been opened.
    fn save_late(mut self, cache_dir: &Path) -> Result<(), String> {
        self.write(cache_dir)?;
        let until = Instant::now() + Duration::from_secs(120);
        for (path, version, answer) in std::mem::take(&mut self.late) {
            let left = until.saturating_duration_since(Instant::now());
            if let Ok(Some(console)) = answer.recv_timeout(left) {
                self.seen.insert(path, (version, console));
            }
        }
        self.write(cache_dir)
    }

    fn write(&self, cache_dir: &Path) -> Result<(), String> {
        // A later scan may be saving its own.
        static WRITING: Mutex<()> = Mutex::new(());
        let _guard = WRITING.lock().unwrap_or_else(|e| e.into_inner());
        if self.seen == self.known {
            return Ok(());
        }
        write_cache(cache_dir, CONSOLES_FILE, &self.seen)
    }

    fn contains(&mut self, exe: &ExeCandidate) -> bool {
        let path = exe.path.to_string_lossy().into_owned();
        let version = (exe.size, exe.modified);
        let entry = self.seen.get(&path).or_else(|| self.known.get(&path));
        if let Some(&entry) = entry.filter(|entry| entry.0 == version) {
            self.seen.insert(path, entry);
            return entry.1;
        }
        if self.time_left.is_zero() {
            return false;
        }
        if self.late.iter().any(|(late, ..)| *late == path) {
            return false;
        }
        let started = Instant::now();
        let (sender, answer) = mpsc::channel();
        let file = exe.path.clone();
        thread::spawn(move || {
            let _ = sender.send(is_console_program(&file));
        });
        let console = answer.recv_timeout(OPENING);
        self.time_left = self.time_left.saturating_sub(started.elapsed());
        match console {
            Ok(Some(console)) => {
                self.seen.insert(path, (version, console));
                console
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                self.late.push((path, version, answer));
                false
            }
            _ => false,
        }
    }
}

/// Whether the program runs in a console window, as its header says. Next to a
/// program with a window of its own it is a helper, such as ffmpeg. None if it
/// cannot be read.
fn is_console_program(path: &Path) -> Option<bool> {
    use std::io::Read;
    let mut head = Vec::new();
    let file = fs::File::open(path).ok()?;
    file.take(4096).read_to_end(&mut head).ok()?;
    let subsystem = || {
        let at = u32::from_le_bytes(head.get(0x3c..0x40)?.try_into().ok()?) as usize;
        let header = head.get(at..)?.strip_prefix(b"PE\0\0")?;
        // Behind the 20 bytes of the file header, the 69th of the optional one.
        header.get(88..90)
    };
    const CONSOLE: [u8; 2] = [3, 0];
    Some(subsystem() == Some(&CONSOLE))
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

/// Cross-language launcher naming conventions (EN / zh / ja) — generic, not
/// tied to any specific program.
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

fn has_launch_hint(stem_lower: &str) -> bool {
    LAUNCH_HINTS.iter().any(|h| stem_lower.contains(h))
}

/// Files that also lie next to unrelated programs. Anything else (libraries,
/// game data, …) belongs to the program beside it.
fn is_loose_file(name: &str) -> bool {
    const LOOSE: &[&str] = &[
        "txt", "md", "pdf", "htm", "html", "url", "lnk", "ini", "cfg", "json", "xml", "log", "zip",
        "7z", "rar", "ico", "png", "jpg", "bat", "cmd", "ps1", "msi",
    ];
    Path::new(name)
        .extension()
        .is_some_and(|e| LOOSE.contains(&e.to_string_lossy().to_lowercase().as_str()))
}

/// Whether a program lies directly in `dir`.
fn holds_program(dir: &Path) -> bool {
    fs::read_dir(dir).is_ok_and(|entries| {
        entries.flatten().any(|entry| {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            name.strip_suffix(".exe")
                .is_some_and(|stem| !is_noise_exe(stem))
        })
    })
}

/// A folder of separate programs ("Tools") rather than one program's own.
/// Only said when nothing in the folder ties its programs together, because a
/// game split into its helper programs is worse than a missed tool.
fn is_collection(name: &str, exes: &[ExeCandidate], subdirs: &[PathBuf]) -> bool {
    const MOST: usize = 20;
    let name = name.to_lowercase();
    if is_generic_container(&name) || exes.len() > MOST {
        return false;
    }
    let own: Vec<_> = subdirs
        .iter()
        .filter(|dir| {
            let name = dir.file_name().unwrap_or_default().to_string_lossy();
            !is_generic_container(&name.to_lowercase()) && holds_program(dir)
        })
        .collect();
    if own.len() >= 2 {
        return true;
    }
    let stems: Vec<_> = exes.iter().map(|e| e.stem.to_lowercase()).collect();
    exes.len() >= 2
        && own.len() == subdirs.len()
        && stems.iter().enumerate().all(|(i, stem)| {
            !has_launch_hint(stem)
                && !stem.contains(&name)
                && !name.contains(stem.as_str())
                // "game" and "game_chs", "tool" and "tool64".
                && stems.iter().enumerate().all(|(j, other)| i == j || !other.starts_with(stem.as_str()))
        })
}

/// Pick the main executable among several in one application folder using only
/// generic signals: launcher-style names, a window of its own, a name matching
/// the folder, then the largest binary (the primary program is almost always
/// the biggest file).
fn pick_main_exe(
    group: &[ExeCandidate],
    app_name: &str,
    mut is_console: impl FnMut(&ExeCandidate) -> bool,
) -> usize {
    // Most folders: no need to read the program's header.
    if group.len() < 2 {
        return 0;
    }
    // "Hollow Knight" and "hollow_knight" are the same name.
    let plain = |name: &str| -> String {
        let letters = name.chars().filter(|c| c.is_alphanumeric());
        letters.flat_map(char::to_lowercase).collect()
    };
    let app = plain(app_name);
    // pythonw.exe runs scripts without ever showing a window; python.exe is
    // the one to start by hand.
    let has_visible_twin = |stem: &str| {
        stem.strip_suffix('w')
            .is_some_and(|twin| group.iter().any(|c| plain(&c.stem) == twin))
    };
    let score = |c: &ExeCandidate| {
        let stem = plain(&c.stem);
        let named =
            !app.is_empty() && !stem.is_empty() && (stem.contains(&app) || app.contains(&stem));
        let unseen = has_visible_twin(&stem);
        let hint = has_launch_hint(&c.stem.to_lowercase());
        (hint, named, !unseen, c.size)
    };
    // The best first, of equal ones the first.
    let mut best: Vec<_> = group.iter().map(score).enumerate().collect();
    best.sort_by_key(|&(_, score)| std::cmp::Reverse(score));
    let (first, (hint, ..)) = best[0];
    best.retain(|(_, score)| score.0 == hint);
    if best.len() == 1 {
        return first;
    }
    // A window of its own counts for more than the rest. Asked in this order,
    // one program is all that has to be read in most folders.
    let with_window =
        |&&(i, (_, _, seen, _)): &&(usize, (bool, bool, bool, u64))| seen && !is_console(&group[i]);
    best.iter().find(with_window).map_or(first, |&(i, _)| i)
}

/// Local secondary drives only. Explicit file search also visits removable
/// storage and RAM disks, while automatic application discovery only visits
/// fixed disks. Network and optical drives are never scanned.
#[cfg(target_os = "windows")]
pub fn secondary_drives(include_removable: bool) -> Vec<String> {
    let system_drive = std::env::var("SystemDrive")
        .unwrap_or_else(|_| "C:".to_string())
        .to_uppercase();
    let mask = unsafe { windows::Win32::Storage::FileSystem::GetLogicalDrives() };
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
        let wanted = match drive_type(b'A' + i as u8) {
            DRIVE_FIXED => true,
            DRIVE_REMOVABLE | DRIVE_RAMDISK => include_removable,
            _ => false,
        };
        if wanted {
            roots.push(prefix + "\\");
        }
    }
    roots
}

#[cfg(not(target_os = "windows"))]
pub fn secondary_drives(_include_removable: bool) -> Vec<String> {
    Vec::new()
}

/// Whether a path is on a drive of this computer, not on another one's.
#[cfg(target_os = "windows")]
pub fn on_local_drive(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return false;
    };
    ![DRIVE_UNKNOWN, DRIVE_NO_ROOT_DIR, DRIVE_REMOTE].contains(&drive_type(letter))
}

#[cfg(not(target_os = "windows"))]
pub fn on_local_drive(_path: &Path) -> bool {
    true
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
    deadline: Instant,
    consoles: Consoles,
}

impl<'a> ScanState<'a> {
    fn new(icons_dir: &'a Path, seen: HashSet<String>, consoles: Consoles) -> Self {
        Self {
            icons_dir,
            apps: Vec::new(),
            seen,
            // Safety valve only: high enough that a normal multi-drive scan
            // always finishes, low enough to bound a truly pathological tree
            // (millions of files). Must NOT truncate real drives — doing so
            // silently drops whatever sorts last (e.g. an "E:\yuzusoft" folder).
            budget: 3_000_000,
            deadline: Instant::now() + Duration::from_secs(120),
            consoles,
        }
    }

    fn out_of_budget(&self) -> bool {
        self.apps.len() >= 2000 || self.budget == 0 || Instant::now() >= self.deadline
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
    /// IS one application (emit one entry, stop descending), unless it is a
    /// collection of separate ones (`is_collection`: emit each); otherwise it
    /// is a container, so recurse into its sub-folders. Self-adapts to any
    /// nesting depth. System folders and installer/updater exes are skipped throughout.
    fn detect(&mut self, dir: &Path, depth: usize, root: &Path) {
        if self.out_of_budget() {
            return;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };

        let mut direct_exes: Vec<ExeCandidate> = Vec::new();
        let mut subdirs: Vec<PathBuf> = Vec::new();
        let mut only_loose_files = true;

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
                only_loose_files =
                    only_loose_files && is_loose_file(&entry.file_name().to_string_lossy());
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
                let metadata = entry.metadata().ok();
                direct_exes.push(ExeCandidate {
                    stem,
                    size: metadata.as_ref().map_or(0, |m| m.len()),
                    modified: metadata.and_then(|m| {
                        let time = m
                            .modified()
                            .ok()?
                            .duration_since(SystemTime::UNIX_EPOCH)
                            .ok()?;
                        u64::try_from(time.as_nanos()).ok()
                    }),
                    path,
                });
            }
        }

        if !direct_exes.is_empty() {
            let name = app_name_for(dir, root);
            if only_loose_files && is_collection(&name, &direct_exes, &subdirs) {
                for exe in direct_exes {
                    self.push_app(exe.stem, &exe.path);
                }
                self.descend(&subdirs, depth, root);
                return;
            }
            let idx = pick_main_exe(&direct_exes, &name, |exe| self.consoles.contains(exe));
            self.push_app(name, &direct_exes[idx].path);
            return;
        }

        self.descend(&subdirs, depth, root);
    }

    fn descend(&mut self, subdirs: &[PathBuf], depth: usize, root: &Path) {
        const MAX_DEPTH: usize = 6;
        if depth < MAX_DEPTH {
            for sub in subdirs {
                if self.out_of_budget() {
                    break;
                }
                self.detect(sub, depth + 1, root);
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

    /// Adds what was found to the Start Menu's `apps`. A disk that was too busy
    /// or too full to be read in time has not lost its programs: then those
    /// found before stay too, as far as they still exist.
    fn add_to(self, apps: &mut Vec<AppItem>, previous: &[AppItem]) -> Consoles {
        let cut_short = self.out_of_budget();
        apps.extend(self.apps);
        if cut_short {
            eprintln!("[FromZero] Drive scan cut short, keeping the programs found before");
            let there = |app: &&AppItem| Path::new(&app.path).exists();
            let previous: Vec<_> = previous.iter().filter(there).cloned().collect();
            keep_libraries(apps, &previous);
        }
        self.consoles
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

/// Append portable applications to an already resolved Start Menu. `previous` is
/// the whole list so far.
pub fn scan_libraries(app_handle: &AppHandle, apps: &mut Vec<AppItem>, previous: &[AppItem]) {
    let Ok(cache_dir) = app_handle.path().app_cache_dir() else {
        return;
    };
    let icons_dir = cache_dir.join("icons");
    let _ = fs::create_dir_all(&icons_dir);

    // Seed dedup with Start Menu targets so a game already pinned there isn't
    // duplicated by the drive walk.
    let mut seen = listed_programs(apps);
    let mut consoles = Consoles::load(&cache_dir);
    add_games(
        apps,
        libraries::installed(),
        &mut seen,
        &icons_dir,
        &mut consoles,
    );
    let mut state = ScanState::new(&icons_dir, seen, consoles);

    let settings = crate::settings::load_settings(app_handle);
    let searched = searched_folders(&settings);
    *READ.lock().unwrap_or_else(|e| e.into_inner()) = readable(&searched, &[]);

    state.auto_scan();

    if !settings.custom_app_dirs.is_empty() {
        state.scan_dirs(&settings.custom_app_dirs);
    }

    let whole = !state.out_of_budget();
    let consoles = state.add_to(apps, &still_searched(previous, &searched));
    if let Err(error) = consoles.save(&cache_dir, whole) {
        eprintln!("[FromZero] Failed to save console programs: {error}");
    }
}

/// The folders that could be read when programs were last looked for in them.
static READ: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Where programs are looked for besides the Start Menu and the desktop.
fn searched_folders(settings: &crate::settings::Settings) -> Vec<String> {
    let mut folders = secondary_drives(false);
    folders.extend(settings.custom_app_dirs.iter().cloned());
    folders
}

/// Those of `folders` that can be read, less the ones `known` to be. A computer
/// that is off would take long to say so.
fn readable(folders: &[String], known: &[String]) -> Vec<String> {
    let new = folders
        .iter()
        .filter(|folder| !known.contains(folder) && !on_network(folder.trim()));
    new.filter(|folder| fs::read_dir(folder.trim()).is_ok())
        .cloned()
        .collect()
}

/// Whether a drive or folder can be read now that could not be the last time: a
/// disk that was plugged in or unlocked since. Leaves the other ones asleep.
pub fn has_new_folder(app_handle: &AppHandle) -> bool {
    let known = READ.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let folders = searched_folders(&crate::settings::load_settings(app_handle));
    !readable(&folders, &known).is_empty()
}

/// The programs below `folders`, without those of a folder that the user has
/// taken off the list.
fn still_searched(apps: &[AppItem], folders: &[String]) -> Vec<AppItem> {
    let folders: Vec<_> = folders
        .iter()
        .map(|folder| PathBuf::from(folder.trim().to_lowercase()))
        .filter(|folder| !folder.as_os_str().is_empty())
        .collect();
    let below = |app: &&AppItem| {
        let path = PathBuf::from(app.path.to_lowercase());
        folders.iter().any(|folder| path.starts_with(folder))
    };
    apps.iter().filter(below).cloned().collect()
}

/// Removes the icons of earlier versions and of apps that are gone.
pub fn remove_old_icons(app_handle: &AppHandle, apps: &[AppItem]) {
    if let Ok(cache) = app_handle.path().app_cache_dir() {
        remove_icons_except(&cache.join("icons"), apps);
    }
}

fn remove_icons_except(dir: &Path, apps: &[AppItem]) {
    let used: HashSet<_> = apps.iter().map(|app| Path::new(&app.icon_path)).collect();
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let file = entry.path();
        // Another extension is an icon being written.
        if file.extension().is_some_and(|e| e == "png") && !used.contains(file.as_path()) {
            let _ = fs::remove_file(file);
        }
    }
}

struct IconExtractionItem {
    target: String,
    icon_path: String,
    path: String,
}

/// Icons that are not cached yet. Recently used apps come first, because the
/// home page is already showing them; those from other computers last.
fn missing_icons(apps: &[AppItem], recent: &[String]) -> Vec<IconExtractionItem> {
    let mut items: Vec<_> = apps
        .iter()
        // Only files and packaged apps have an icon to extract.
        .filter(|app| !Path::new(&app.icon_path).exists())
        .filter(|app| {
            is_packaged(&app.path) || on_network(&app.target) || Path::new(&app.target).is_file()
        })
        .map(|app| IconExtractionItem {
            target: app.target.clone(),
            icon_path: app.icon_path.clone(),
            path: app.path.clone(),
        })
        .collect();
    items.sort_by_key(|item| (on_network(&item.target), !recent.contains(&item.path)));
    items
}

/// Extracts the missing icons of `apps[start..]` on a thread of its own; the
/// page swaps in each one as soon as its file is written.
pub fn trigger_icon_extraction(app_handle: AppHandle, apps: Arc<[AppItem]>, start: usize) {
    thread::spawn(move || {
        let recent = crate::settings::load_settings(&app_handle).recent_apps;
        #[cfg(target_os = "windows")]
        let com = crate::shell::ComApartment::enter();
        #[cfg(target_os = "windows")]
        let mut reader = crate::shell::ShortcutReader::new().ok();
        for item in missing_icons(apps.get(start..).unwrap_or_default(), &recent) {
            #[cfg(target_os = "windows")]
            let png = Path::new(&item.icon_path);
            #[cfg(target_os = "windows")]
            let (path, target) = (Path::new(&item.path), Path::new(&item.target));
            #[cfg(target_os = "windows")]
            let is_lnk = path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("lnk"));
            #[cfg(target_os = "windows")]
            match match &mut reader {
                _ if is_packaged(&item.path) => {
                    crate::shell::save_shell_icon(&com, &item.path, png)
                }
                Some(reader) if is_lnk => reader.save_icon(path, target, png),
                _ => crate::shell::save_icon(&com, &icon_file(&item.target), png),
            } {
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

    fn no_consoles() -> Consoles {
        Consoles::load(Path::new(""))
    }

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
        let mut apps: Vec<AppItem> = ["nas", "a", "cached", "b", "dead", "folder", "c"]
            .iter()
            .map(|name| make_app_item(name.to_string(), name.to_string(), exe.clone(), &dir))
            .collect();
        // Not looked at yet: that can take long.
        apps[0].target = r"\\nas\tools\app.exe".into();
        apps[2].icon_path = file("cached.png");
        apps[4].target = dir.join("gone.exe").to_string_lossy().into_owned();
        apps[5].target = dir.to_string_lossy().into_owned();

        let recent = ["nas", "c", "not installed"].map(str::to_string);
        let paths: Vec<_> = missing_icons(&apps, &recent)
            .into_iter()
            .map(|item| item.path)
            .collect();
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(paths, ["c", "a", "b", "nas"]);
    }

    #[test]
    fn a_changed_program_gets_a_new_icon_and_the_old_one_goes() {
        let dir = std::env::temp_dir().join(format!("fz-new-icon-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("app.exe");
        fs::write(&exe, b"1").unwrap();
        let exe_path = exe.to_string_lossy().into_owned();
        let item = || make_app_item("App".into(), "a.lnk".into(), exe_path.clone(), &dir);
        let old = item();
        assert_eq!(old, item());
        fs::write(&old.icon_path, b"x").unwrap();
        let later = SystemTime::now() + Duration::from_secs(5);
        let file = fs::File::options().write(true).open(&exe).unwrap();
        file.set_modified(later).unwrap();
        let new = item();
        assert_ne!(new.icon_path, old.icon_path);
        fs::write(&new.icon_path, b"x").unwrap();
        remove_icons_except(&dir, std::slice::from_ref(&new));
        assert!(!Path::new(&old.icon_path).exists());
        assert!(Path::new(&new.icon_path).exists() && exe.exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_app_is_recognized_after_an_update_moved_it() {
        let apps: Vec<_> = [
            (r"C:\Menu\Blender 4.5.lnk", r"C:\Blender 4.5\blender.exe"),
            (r"D:\Tools\Everything-1.5.0\Everything.exe", ""),
            (r"D:\Tools\Python313\python.exe", ""),
            (r"D:\Tools\Python314\python.exe", ""),
            (r"D:\Recorder\Recorder.exe", r"D:\Recorder\Recorder.exe"),
            (r"D:\Tools\a.exe", r"D:\Tools\a.exe"),
            (r"D:\Tools\b.exe", r"D:\Tools\b.exe"),
            ("steam://rungameid/620", r"D:\Steam\Portal 2\portal2.exe"),
            ("steam://rungameid/400", r"D:\Steam\Portal\hl2.exe"),
        ]
        .iter()
        .map(|(path, target)| {
            make_app_item("".into(), path.to_string(), target.to_string(), "".as_ref())
        })
        .collect();
        for (old, new) in [
            (r"C:\Menu\Blender 4.2.lnk", Some(apps[0].path.as_str())),
            (
                r"D:\Tools\Everything-1.4.1.1024\Everything.exe",
                Some(&apps[1].path),
            ),
            // The program itself was listed; now the store's link is.
            (r"d:\steam\portal 2\Portal2.exe", Some(&apps[7].path)),
            // Another program of the folder is the main one now.
            (r"D:\recorder\ffmpeg.exe", Some(&apps[4].path)),
            (r"D:\Tools\c.exe", None),
            // Still there, one of two, another drive, and another game.
            (r"D:\Tools\Python313\python.exe", None),
            (r"D:\Tools\Python312\python.exe", None),
            (r"E:\Tools\Everything-1.4.1.1024\Everything.exe", None),
            ("steam://rungameid/70", None),
        ] {
            assert_eq!(moved_to(old, &apps), new, "{old}");
        }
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
    }

    #[test]
    fn programs_that_uninstall_others_or_help_are_apps() {
        let listed = |name: &str, target: &str, arguments: &str| {
            let shortcut = Shortcut {
                name: name.into(),
                path: "a.lnk".into(),
                target: target.into(),
                arguments: arguments.into(),
            };
            !shortcut_apps(vec![shortcut], Path::new("")).is_empty()
        };
        for (name, target) in [
            ("Geek Uninstaller", "D:\\Geek\\geek.exe"),
            (
                "HiBit Uninstaller",
                "C:\\HiBit Uninstaller\\HiBitUninstaller.exe",
            ),
            ("BCUninstaller", "C:\\BCUninstaller\\BCUninstaller.exe"),
            ("Phone Helper", "C:\\Phone\\helper.exe"),
        ] {
            assert!(listed(name, target, ""), "{name}");
        }
        for (name, target, arguments) in [
            ("Uninstall", "C:\\App\\remove.exe", ""),
            ("App Uninstall", "C:\\App\\remove.exe", ""),
            ("UninstallApp", "C:\\App\\remove.exe", ""),
            ("OnlineHelp", "C:\\App\\app.chm", ""),
            ("卸载微信", "C:\\WeChat\\remove.exe", ""),
            ("App Uninstaller", "C:\\App\\unins000.exe", ""),
            ("App Uninstaller", "C:\\App\\Uninstaller.exe", ""),
            ("App Uninstaller", "C:\\App\\setup.exe", "/remove"),
            ("App Uninstaller", "C:\\App\\remove.bat", ""),
            ("Uninstall Geek Uninstaller", "D:\\Geek\\unins000.exe", ""),
            ("Help", "C:\\App\\app.chm", ""),
            ("App-Help", "C:\\App\\app.chm", ""),
            ("使用帮助", "C:\\App\\app.chm", ""),
        ] {
            assert!(!listed(name, target, arguments), "{name}");
        }
    }

    #[test]
    fn shortcuts_are_found_in_nested_folders_after_the_parent() {
        let dir = std::env::temp_dir().join(format!("fz-menu-{}", std::process::id()));
        fs::create_dir_all(dir.join("a/b")).unwrap();
        for file in ["a/b/deep.lnk", "a/one.URL", "z.lnk", "a/readme.txt"] {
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
        assert_eq!(names, ["z.lnk", "one.URL", "deep.lnk"]);
    }

    #[test]
    fn the_program_behind_an_app_is_known_by_name() {
        let calculator = "shell:AppsFolder\\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App";
        assert_eq!(
            program_name(calculator, "Windows 应用"),
            "WindowsCalculator"
        );
        assert_eq!(
            program_name("a.lnk", "C:\\Windows\\System32\\cmd.EXE"),
            "cmd"
        );
        assert_eq!(program_name("a.lnk", "C:\\Menu\\a.lnk"), "");
        // A shortcut that runs a script is not "cmd".
        let shortcut = |name: &str, arguments: &str| Shortcut {
            name: name.into(),
            path: name.into(),
            target: "C:\\cmd.exe".into(),
            arguments: arguments.into(),
        };
        let shortcuts = vec![
            shortcut("命令提示符", ""),
            shortcut("VS Prompt", "/k vars.bat"),
        ];
        let programs: Vec<_> = shortcut_apps(shortcuts, Path::new(""))
            .into_iter()
            .map(|app| app.program)
            .collect();
        assert_eq!(programs, ["cmd", ""]);
    }

    #[test]
    fn a_shortcut_shown_under_another_name_keeps_its_own() {
        let item = |name: &str, path: &str| {
            make_app_item(name.into(), path.into(), String::new(), Path::new(""))
        };
        let path = "C:\\Menu\\System Tools\\Command Prompt.lnk";
        assert_eq!(item("命令提示符", path).file_name(), Some("Command Prompt"));
        assert_eq!(item("Command Prompt", path).file_name(), None);
        assert_eq!(item("Game", "D:\\Game\\start.exe").file_name(), None);
        let calculator = "shell:AppsFolder\\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App";
        assert_eq!(item("计算器", calculator).file_name(), None);
    }

    #[test]
    fn game_links_are_apps_and_web_links_are_not() {
        let dir = std::env::temp_dir().join(format!("fz-url-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let icon = dir.join("620.ico");
        fs::write(&icon, b"x").unwrap();
        let file = |name: &str, text: String| {
            let path = dir.join(name);
            fs::write(&path, text).unwrap();
            path
        };
        let game = file(
            "Portal 2.url",
            format!(
                "[InternetShortcut]\r\nIconFile={}\r\nurl=steam://rungameid/620\r\n",
                icon.display()
            ),
        );
        let no_icon = file("B.url", "[InternetShortcut]\nURL=uplay://launch/1".into());
        let web = file("Website.url", "URL=HTTPS://example.org".into());
        let empty = file("Empty.url", "URL=".into());
        let shortcut = url_shortcut(&game).unwrap();
        assert_eq!(shortcut.name, "Portal 2");
        assert_eq!(shortcut.arguments, "steam://rungameid/620");
        assert_eq!(icon_file(&shortcut.target), icon);
        assert_eq!(icon_file(no_icon.to_str().unwrap()), no_icon);
        assert!(url_shortcut(&web).is_none());
        assert!(url_shortcut(&empty).is_none());
        // A folder with a Chinese name, as Windows writes it on a Chinese system.
        #[cfg(target_os = "windows")]
        {
            let icon = dir.join("游戏.ico");
            fs::write(&icon, b"x").unwrap();
            let text = format!("URL=steam://rungameid/1\r\nIconFile={}\\", dir.display());
            let mut bytes = text.into_bytes();
            bytes.extend(b"\xD3\xCE\xCF\xB7.ico\r\n");
            let game = dir.join("gbk.url");
            fs::write(&game, bytes).unwrap();
            assert_eq!(
                url_shortcut(&game).unwrap().arguments,
                "steam://rungameid/1"
            );
            assert_eq!(icon_file(game.to_str().unwrap()), icon);
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_steam_game_is_listed_once_and_started_by_steam() {
        let top = std::env::temp_dir().join(format!("fz-games-{}", std::process::id()));
        libraries::tests::install(
            &top,
            &[
                ("Steam", 367520, "Hollow Knight", "Hollow Knight", 4),
                ("Library", 620, "Portal 2", "Portal 2", 4),
                ("Library", 2358720, "黑神话：悟空", "BlackMythWukong", 4),
                ("Library", 380, "Half-Life 2: Episode One", "Half-Life 2", 4),
                ("Library", 220, "Half-Life 2", "Half-Life 2", 4),
                ("Library", 292030, "The Witcher 3", "Witcher3", 4),
            ],
        );
        let file = |path: &str| {
            let path = top.join(path.replace('/', std::path::MAIN_SEPARATOR_STR));
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, b"x").unwrap();
            path.to_string_lossy().into_owned()
        };
        file("Steam/steam.exe");
        file("Steam/steamapps/common/Hollow Knight/hollow_knight.exe");
        file("Library/steamapps/common/Portal 2/portal2.exe");
        let b1 = file("Library/steamapps/common/BlackMythWukong/b1.exe");
        let witcher = file("Library/steamapps/common/Witcher3/bin/x64/witcher3.exe");
        file("Library/steamapps/common/Half-Life 2/hl2.exe");
        // Not from Steam, but put there.
        file("Library/steamapps/common/Copied/copied.exe");
        let shortcut = file("Portal 2.url");
        fs::write(
            &shortcut,
            "[InternetShortcut]\r\nURL=steam://rungameid/620\r\n",
        )
        .unwrap();
        let start_menu = [
            make_app_item("Portal 2".into(), shortcut.clone(), shortcut, &top),
            make_app_item("巫师 3".into(), "witcher.lnk".into(), witcher, &top),
        ];

        let mut apps = start_menu.to_vec();
        let mut seen = apps.iter().map(|a| a.target.to_lowercase()).collect();
        let games = libraries::steam_games(&top.join("Steam"));
        add_games(&mut apps, games, &mut seen, &top, &mut no_consoles());
        let mut state = ScanState::new(&top, seen, no_consoles());
        for folder in ["Steam", "Library"] {
            state.detect(&top.join(folder), 0, &top.join(folder));
        }
        apps.extend(state.apps);
        let mut names: Vec<_> = apps.iter().map(|a| a.name.as_str()).collect();
        names.sort();
        assert_eq!(
            names,
            [
                "Copied",
                "Half-Life 2",
                "Half-Life 2: Episode One",
                "Hollow Knight",
                "Portal 2",
                "Steam",
                "巫师 3",
                "黑神话：悟空"
            ]
        );
        let wukong = apps.iter().find(|a| a.name == "黑神话：悟空").unwrap();
        assert_eq!(wukong.path, "steam://rungameid/2358720");
        assert_eq!((&wukong.target, wukong.program.as_str()), (&b1, "b1"));

        // They stay when only the Start Menu is read again, until it has them.
        let mut again = start_menu.to_vec();
        keep_libraries(&mut again, &apps);
        assert_eq!(again.len(), apps.len());
        let shortcut = file("Hollow Knight.url");
        fs::write(&shortcut, "URL=steam://rungameid/367520").unwrap();
        let mut again = vec![make_app_item(
            "空洞骑士".into(),
            shortcut.clone(),
            shortcut,
            &top,
        )];
        keep_libraries(&mut again, &apps);
        assert!(again.iter().all(|a| a.name != "Hollow Knight"));
        fs::remove_dir_all(&top).unwrap();
    }

    #[test]
    fn a_program_is_found_by_its_own_name_whatever_its_only_shortcut_tells_it() {
        let program = |all: &[(&str, &str, &str)]| {
            let shortcuts = all.iter().map(|(dir, target, arguments)| Shortcut {
                name: "App".into(),
                path: format!("C:\\{dir}\\App.lnk"),
                target: target.to_string(),
                arguments: arguments.to_string(),
            });
            let apps = shortcut_apps(shortcuts.collect(), Path::new(""));
            apps[0].program.clone()
        };
        let menu = "Start Menu";
        let task_manager = (menu, "C:\\taskmgr.exe", "/7");
        assert_eq!(program(&[task_manager]), "taskmgr");
        assert_eq!(
            program(&[(
                menu,
                "C:\\Discord\\Update.exe",
                "--processStart Discord.exe"
            )]),
            ""
        );
        assert_eq!(program(&[("Desktop", "C:\\yuzu.exe", "-f 1")]), "");
        // YouTube, installed as an app: not an answer to "chrome".
        let web_app = (
            menu,
            "C:\\chrome_proxy.exe",
            "--profile-directory=Default --app-id=agimnkijcaahngcdmfeangaknmldooml",
        );
        assert_eq!(program(&[web_app]), "");
        let chrome = "C:\\chrome.exe";
        assert_eq!(
            program(&[(menu, chrome, "--app-id=mail"), (menu, chrome, "")]),
            ""
        );
    }

    #[test]
    fn a_program_with_shortcuts_in_two_places_is_listed_once() {
        let shortcut = |path: &str, target: &str, arguments: &str| Shortcut {
            name: path.to_string(),
            path: path.to_string(),
            target: target.to_string(),
            arguments: arguments.to_string(),
        };
        let steam = "steam://rungameid/620";
        let menu = [
            shortcut("menu app.lnk", "D:\\App\\app.exe", ""),
            shortcut("menu game.url", "menu game.url", steam),
        ];
        let desktop = [
            shortcut("app.lnk", "d:\\app\\APP.exe", ""),
            shortcut("game.url", "game.url", steam),
            shortcut("only here.lnk", "D:\\Tool\\tool.EXE", ""),
            shortcut("store app.lnk", "store app.lnk", ""),
            shortcut("photos.lnk", "D:\\Photos", ""),
            shortcut("essay.lnk", "D:\\essay.docx", ""),
        ];
        let chrome =
            |path: &str, arguments: &str| shortcut(path, "C:\\Chrome\\chrome.exe", arguments);
        let browser = [
            chrome("menu chrome.lnk", "--source-shortcut-location=start-menu"),
            chrome("chrome.lnk", "--source-shortcut-location=desktop"),
            chrome(
                "mail.lnk",
                "--source-shortcut-location=desktop --app-id=mail",
            ),
        ];
        let all = menu
            .into_iter()
            .chain(desktop.into_iter().filter(starts_program))
            .chain(browser);
        let apps = shortcut_apps(all.collect(), Path::new(""));
        let names: Vec<_> = apps.iter().map(|app| app.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "menu app.lnk",
                "menu game.url",
                "only here.lnk",
                "menu chrome.lnk",
                "mail.lnk"
            ]
        );
        assert_eq!(apps[3].program, "chrome");
        assert_eq!(apps[4].program, "");
    }

    #[test]
    fn a_game_on_the_desktop_does_not_hide_its_emulator() {
        let emulator = "D:\\Yuzu\\yuzu.exe";
        let names = |path: &str, arguments: &str| {
            let shortcut = Shortcut {
                name: "Zelda".into(),
                path: path.into(),
                target: emulator.into(),
                arguments: arguments.into(),
            };
            let mut apps = shortcut_apps(vec![shortcut], Path::new(""));
            let mut state = ScanState::new(Path::new(""), listed_programs(&apps), no_consoles());
            state.push_app("Yuzu".into(), Path::new(emulator));
            let menu = apps.clone();
            state.add_to(&mut apps, &[]);
            // Nor when only the shortcuts are read again.
            let mut again = menu;
            keep_libraries(&mut again, &apps);
            assert_eq!(again, apps);
            apps.into_iter().map(|a| a.name).collect::<Vec<_>>()
        };
        let desktop = "C:\\Users\\me\\Desktop\\Zelda.lnk";
        let menu = format!("C:\\ProgramData\\{PROGRAMS}\\Zelda.lnk");
        assert_eq!(names(desktop, "-f -g D:\\zelda.nsp"), ["Zelda", "Yuzu"]);
        assert_eq!(names(desktop, ""), ["Zelda"]);
        // An installed program, started as its maker wants.
        assert_eq!(names(&menu, "/start"), ["Zelda"]);
    }

    #[test]
    fn a_game_does_not_inherit_the_place_of_its_emulator() {
        let shortcut = |name: &str, arguments: &str| Shortcut {
            name: name.into(),
            path: format!("C:\\Users\\me\\Desktop\\{name}.lnk"),
            target: "D:\\Yuzu 1.1\\yuzu.exe".into(),
            arguments: arguments.into(),
        };
        let game = shortcut("Zelda", "-f -g D:\\zelda.nsp");
        let mut apps = shortcut_apps(vec![game], Path::new(""));
        let old = "D:\\Yuzu 1.1\\yuzu.exe";
        // The drive is not there.
        assert_eq!(moved_to(old, &apps), None);
        // A new version, or a shortcut of its own, does.
        let new = "D:\\Yuzu 1.2\\yuzu.exe";
        apps.push(make_app_item(
            "Yuzu".into(),
            new.into(),
            new.into(),
            "".as_ref(),
        ));
        assert_eq!(moved_to(old, &apps), Some(new));
        apps.extend(shortcut_apps(vec![shortcut("Yuzu", "")], Path::new("")));
        assert_eq!(moved_to(old, &apps), Some(apps[2].path.as_str()));
    }

    #[test]
    fn a_start_menu_refresh_keeps_portable_programs() {
        let item = |name: &str, path: &str, target: &str| {
            make_app_item(name.into(), path.into(), target.into(), Path::new(""))
        };
        let previous = [
            item("Removed", "old.lnk", "Old.exe"),
            item("Calculator", "shell:AppsFolder\\calc!App", "Windows 应用"),
            item("Portable", "D:\\P\\p.exe", "D:\\P\\p.exe"),
            item("Pinned", "D:\\Q\\Q.exe", "D:\\Q\\Q.exe"),
        ];
        let mut apps = vec![item("Pinned", "q.lnk", "D:\\Q\\q.exe")];
        keep_libraries(&mut apps, &previous);
        let paths: Vec<_> = apps.iter().map(|a| a.path.as_str()).collect();
        assert_eq!(paths, ["q.lnk", "D:\\P\\p.exe"]);
    }

    #[test]
    fn a_drive_scan_that_ran_out_of_time_loses_no_programs() {
        let dir = std::env::temp_dir().join(format!("fz-cut-{}", std::process::id()));
        let program = |name: &str| {
            let exe = dir.join(name).join("app.exe");
            fs::create_dir_all(exe.parent().unwrap()).unwrap();
            fs::write(&exe, b"x").unwrap();
            let path = exe.to_string_lossy().into_owned();
            make_app_item(name.into(), path.clone(), path, Path::new(""))
        };
        let previous = [program("Riddle"), program("Gone"), program("Tool")];
        fs::remove_dir_all(dir.join("Gone")).unwrap();
        let names = |in_time: bool| {
            let mut state = ScanState::new(Path::new(""), HashSet::new(), no_consoles());
            state.detect(&dir.join("Riddle"), 0, &dir);
            if !in_time {
                state.deadline = Instant::now();
            }
            let mut apps = Vec::new();
            state.add_to(&mut apps, &previous);
            apps.into_iter().map(|a| a.name).collect::<Vec<_>>()
        };
        assert_eq!(names(true), ["Riddle"]);
        assert_eq!(names(false), ["Riddle", "Tool"]);
        let folders = [
            dir.join("Tool").to_string_lossy().to_uppercase(),
            " ".into(),
        ];
        let kept = still_searched(&previous, &folders);
        assert_eq!(kept.iter().map(|a| &a.name).collect::<Vec<_>>(), ["Tool"]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_disk_that_was_plugged_in_since_is_noticed() {
        let disk = std::env::temp_dir().join(format!("fz-disk-{}", std::process::id()));
        let folders = [
            std::env::temp_dir().to_string_lossy().into_owned(),
            format!(" {} ", disk.display()),
            r"\\nas\tools".to_string(),
        ];
        let known = readable(&folders, &[]);
        assert_eq!(known, folders[..1]);
        assert!(readable(&folders, &known).is_empty());
        fs::create_dir(&disk).unwrap();
        assert_eq!(readable(&folders, &known), folders[1..2]);
        fs::remove_dir(&disk).unwrap();
    }

    /// The names found below a folder `name` that holds `files`.
    fn found_in(name: &str, files: &[&str]) -> Vec<String> {
        let top = std::env::temp_dir().join(format!("fz-lib-{}-{name}", std::process::id()));
        let root = top.join(name);
        for file in files {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"x").unwrap();
        }
        let mut state = ScanState::new(Path::new(""), HashSet::new(), no_consoles());
        state.detect(&root, 0, &root);
        fs::remove_dir_all(&top).unwrap();
        let mut names: Vec<_> = state.apps.into_iter().map(|a| a.name).collect();
        names.sort();
        names
    }

    #[test]
    fn every_program_in_a_folder_of_tools_is_found() {
        assert_eq!(
            found_in(
                "Tools",
                &["rufus.exe", "cpu-z.exe", "readme.txt", "PotPlayer/pot.exe"]
            ),
            ["PotPlayer", "cpu-z", "rufus"]
        );
        // One stray program does not hide the folders beside it.
        assert_eq!(
            found_in("Soft", &["rufus.exe", "A/a.exe", "B/b.exe", "docs/x.txt"]),
            ["A", "B", "rufus"]
        );
    }

    #[test]
    fn one_program_with_helpers_stays_one_entry() {
        for (name, files) in [
            ("Zed", &["zed.exe", "probe.exe", "core.dll"][..]),
            ("Riddle", &["a.exe", "b.exe", "data.xp3"]),
            ("Novel", &["novel.exe", "viewer.exe"]),
            ("Story", &["启动.exe", "engine.exe"]),
            ("Tale", &["main.exe", "main_chs.exe"]),
            ("Saga", &["x.exe", "y.exe", "data/scene.pck"]),
            ("Epic", &["x.exe", "bin/y.exe", "x64/z.exe"]),
        ] {
            assert_eq!(found_in(name, files), [name]);
        }
    }

    #[test]
    fn the_program_of_a_folder_is_not_one_of_its_helpers() {
        let top = std::env::temp_dir().join(format!("fz-main-{}", std::process::id()));
        // The start of a real program: 2 has windows, 3 a console.
        let exe = |subsystem: u8, size: usize| {
            let mut bytes = vec![0; size];
            bytes[..2].copy_from_slice(b"MZ");
            bytes[0x3c] = 0x80;
            bytes[0x80..0x84].copy_from_slice(b"PE\0\0");
            bytes[0x80 + 24 + 68] = subsystem;
            bytes
        };
        let main = |folder: &str, files: &[(&str, u8, usize)]| {
            let dir = top.join(folder);
            fs::create_dir_all(&dir).unwrap();
            for &(name, subsystem, kb) in files {
                fs::write(dir.join(name), exe(subsystem, kb * 1024)).unwrap();
            }
            fs::write(dir.join("core.dll"), b"x").unwrap();
            let mut state = ScanState::new(Path::new(""), HashSet::new(), no_consoles());
            state.detect(&dir, 0, &top);
            let found: Vec<_> = state
                .apps
                .iter()
                .map(|app| {
                    let path = Path::new(&app.path);
                    path.file_name().unwrap().to_string_lossy().into_owned()
                })
                .collect();
            found.join(" ")
        };
        // The sizes of a game made with Unity.
        let handler = ("UnityCrashHandler64.exe", 2, 1090);
        assert_eq!(
            main("空洞骑士", &[("hollow_knight.exe", 2, 638), handler]),
            "hollow_knight.exe"
        );
        let files = [("hollow_knight.exe", 2, 638), ("Viewer.exe", 2, 2100)];
        assert_eq!(main("Hollow Knight", &files), "hollow_knight.exe");
        // A recorder with the tools it calls.
        let files = [("Recorder.exe", 2, 300), ("ffmpeg.exe", 3, 3000)];
        assert_eq!(main("录屏", &files), "Recorder.exe");
        // pythonw.exe has no console, but no window either.
        let files = [("python.exe", 3, 103), ("pythonw.exe", 2, 104)];
        assert_eq!(main("Python", &files), "python.exe");
        // The name fits the one for the command line better.
        let files = [
            ("7z.exe", 3, 557),
            ("7zFM.exe", 2, 952),
            ("7zG.exe", 2, 701),
        ];
        assert_eq!(main("7-Zip", &files), "7zFM.exe");
        // Both are smaller than a megabyte.
        let files = [("a.exe", 2, 60), ("Toolbox.exe", 2, 700)];
        assert_eq!(main("工具", &files), "Toolbox.exe");
        let files = [("ffmpeg.exe", 3, 900), ("ffprobe.exe", 3, 800)];
        assert_eq!(main("转码", &files), "ffmpeg.exe");
        fs::remove_dir_all(&top).unwrap();
    }

    #[test]
    fn a_program_is_opened_once_to_see_whether_it_has_a_window() {
        let dir = std::env::temp_dir().join(format!("fz-console-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tool.exe");
        let write = |subsystem: u8| {
            let mut bytes = vec![0; 200];
            bytes[0x3c] = 0x40;
            bytes[0x40..0x44].copy_from_slice(b"PE\0\0");
            bytes[0x40 + 24 + 68] = subsystem;
            fs::write(&path, bytes).unwrap();
        };
        let tool = |day: u64| ExeCandidate {
            stem: "tool".into(),
            size: 200,
            modified: Some(day),
            path: path.clone(),
        };
        write(3);
        let mut consoles = Consoles::load(&dir);
        assert!(consoles.contains(&tool(1)));
        consoles.save(&dir, true).unwrap();
        // Another program, but nothing about the file says so: not opened again.
        write(2);
        let mut consoles = Consoles::load(&dir);
        assert!(consoles.contains(&tool(1)));
        assert!(!consoles.contains(&tool(2)));
        // One that is too slow to open is left for the next time.
        let mut consoles = Consoles::load(&dir);
        consoles.time_left = Duration::ZERO;
        assert!(!consoles.contains(&tool(2)));
        // It was not seen, but not everything was looked at.
        Consoles::load(&dir).save(&dir, false).unwrap();
        assert_eq!(Consoles::load(&dir).known.len(), 1);
        Consoles::load(&dir).save(&dir, true).unwrap();
        assert!(Consoles::load(&dir).known.is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_program_that_is_slow_to_open_is_known_the_next_time() {
        let dir = std::env::temp_dir().join(format!("fz-late-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let slow = ExeCandidate {
            stem: "slow".into(),
            size: 1,
            modified: None,
            path: dir.join("slow.exe"),
        };
        let mut consoles = Consoles::load(&dir);
        let (sender, answer) = mpsc::channel();
        let path = slow.path.to_string_lossy().into_owned();
        consoles.late.push((path, (1, None), answer));
        // Not opened a second time meanwhile.
        assert!(!consoles.contains(&slow));
        assert_eq!(consoles.late.len(), 1);
        sender.send(Some(true)).unwrap();
        consoles.save_late(&dir).unwrap();
        assert!(Consoles::load(&dir).contains(&slow));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_shortcut_is_called_what_its_program_is() {
        for (stem, name) in [
            ("tool.exe - 快捷方式", "tool"),
            ("tool.EXE - Shortcut", "tool"),
            ("画图 - 快捷方式 (2)", "画图"),
            ("Half-Life (2)", "Half-Life (2)"),
            ("a.b - 快捷方式", "a.b"),
            ("快捷方式", "快捷方式"),
            (" - 快捷方式", " - 快捷方式"),
            (".exe - Shortcut", ".exe"),
        ] {
            assert_eq!(without_shortcut_words(stem), name);
        }
    }

    #[test]
    fn few_programs_are_opened_to_pick_one() {
        let mk = |stem: &str, size: u64| ExeCandidate {
            stem: stem.into(),
            size,
            modified: None,
            path: PathBuf::from(stem),
        };
        let group = [mk("x", 1), mk("app", 2), mk("y", 9), mk("z", 8)];
        let picked = |consoles: &[&str]| {
            let mut asked = Vec::new();
            let i = pick_main_exe(&group, "App", |exe| {
                asked.push(exe.stem.clone());
                consoles.contains(&&*exe.stem)
            });
            (group[i].stem.clone(), asked.join(" "))
        };
        assert_eq!(picked(&[]), ("app".into(), "app".into()));
        assert_eq!(picked(&["app"]), ("y".into(), "app y".into()));
        assert_eq!(
            picked(&["x", "app", "y", "z"]),
            ("app".into(), "app y z x".into())
        );
        let group = [mk("启动", 1), mk("app", 2)];
        assert_eq!(pick_main_exe(&group, "App", |_| panic!()), 0);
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
        assert!(is_noise_exe("ueprereqsetup_x64"));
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
            modified: None,
            path: PathBuf::from(format!(r"E:\lib\g\{}.exe", stem)),
        };
        // Launcher-style name wins even against a larger engine binary.
        let a = [mk("nine_kokoiro", 50 * 1024 * 1024), mk("启动游戏", 1024)];
        assert_eq!(pick_main_exe(&a, "9-nine", |_| false), 1);

        // No hint and no name match -> largest binary wins.
        let b = [mk("tool", 1024), mk("bigapp", 90 * 1024 * 1024)];
        assert_eq!(pick_main_exe(&b, "SomeApp", |_| false), 1);

        // Name matching the app folder wins over a bigger unrelated binary.
        let c = [
            mk("helper2", 80 * 1024 * 1024),
            mk("PhotoShop", 5 * 1024 * 1024),
        ];
        assert_eq!(pick_main_exe(&c, "PhotoShop", |_| false), 1);
    }
}
