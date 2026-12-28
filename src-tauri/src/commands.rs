use crate::indexer::{self, AppItem};
use crate::matching::{AppKeys, Query};
use crate::order::Name;
use crate::settings::{self, Settings};
use crate::usage::{self, Usage};
use crate::walk::{Facts, Stage, Walk};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State};

/// Publish names and their search keys together on every index refresh.
/// File opening can share the immutable allowlist without cloning every string.
#[derive(Default)]
pub struct AppIndex {
    items: Arc<[AppItem]>,
    keys: Vec<AppKeys>,
}

impl AppIndex {
    fn new(apps: &[AppItem]) -> Self {
        Self {
            items: Arc::from(apps),
            keys: apps
                .iter()
                .map(|app| AppKeys::new(&app.name, &app.program).or_name(app.file_name()))
                .collect(),
        }
    }

    /// `used` ranks an app that is often used above a slightly better match, and
    /// of equally good ones the one used most first.
    fn search(
        &self,
        query: &str,
        limit: Option<usize>,
        used: impl Fn(&str) -> (u32, u32),
    ) -> Vec<AppItem> {
        let limit = limit.unwrap_or(self.items.len()).min(self.items.len());
        let query = Query::new(query);
        if query.is_empty() || limit == 0 {
            return self.items[..limit].to_vec();
        }

        // Keep only the best visible rows. Of equally good ones, those typed out to
        // their end come first; the original position breaks ties between
        // shortcuts with identical display names, as in a stable sort.
        let mut best = BinaryHeap::new();
        for (i, (app, keys)) in self.items.iter().zip(&self.keys).enumerate() {
            let score = keys.score(&query);
            if score == 0 {
                continue;
            }
            let (bonus, launches) = used(&app.path);
            let order = (Reverse(score + bonus), Reverse(launches));
            let key = (order, !keys.is_typed_out(&query), keys.name.as_str(), i);
            if best.len() < limit {
                best.push(key);
            } else if let Some(mut worst) = best.peek_mut() {
                if key < *worst {
                    *worst = key;
                }
            }
        }
        best.into_sorted_vec()
            .into_iter()
            .map(|(.., i)| self.items[i].clone())
            .collect()
    }
}

pub struct AppState {
    pub apps: Mutex<AppIndex>,
    pub usage: Mutex<Usage>,
    pub refresh_lock: Mutex<()>,
    pub scanned: Mutex<Option<LastScan>>,
    pub search_epoch: Arc<AtomicU64>,
    /// What file searches have read since the launcher was opened, and whether
    /// that is for the search without the other drives.
    pub walk: Mutex<Option<(bool, Arc<Walk>)>>,
    pub settings_lock: Mutex<()>,
    pub shortcut: Mutex<ShortcutStatus>,
    pub tray: Mutex<Option<tauri::tray::TrayIcon>>,
    /// The program the user has been asked about and not yet answered.
    pub pending_program: Mutex<Option<Program>>,
}

/// When the app list was last brought up to date. None until the page has the
/// first list.
pub struct LastScan {
    start_menu: Instant,
    libraries: Instant,
}

// A page focus IPC can reach start_for_epoch while the summon is still
// creating its inactive WGC pool. Give the worker a head start, with a
// bound so a stuck pre-warm cannot hold up an independent page start.
#[cfg(target_os = "windows")]
static WARMING: tauri::async_runtime::Mutex<()> = tauri::async_runtime::Mutex::const_new(());

/// The pre-warm and the page use the same blocking pool and focus checks.
fn start_capture(
    window: tauri::WebviewWindow,
    epoch: u64,
    shown: Option<std::sync::mpsc::Receiver<()>>,
) -> tauri::async_runtime::JoinHandle<Result<(), String>> {
    tauri::async_runtime::spawn_blocking(move || {
        if epoch != crate::capture::lifecycle_epoch() {
            return Ok(());
        }
        #[cfg(target_os = "windows")]
        let _warming = shown.as_ref().and_then(|_| WARMING.try_lock().ok());
        #[cfg(target_os = "windows")]
        let prepared = shown
            .as_ref()
            .and_then(|_| crate::native_glass::prepare_capture());
        // Preparing a pool can finish before show() even starts. Wait on
        // the worker only, and abandon it if the summon did not finish.
        if shown.is_some_and(|signal| signal.recv().is_err()) {
            return Ok(());
        }
        crate::capture::start_for_epoch(
            epoch,
            &window,
            #[cfg(target_os = "windows")]
            prepared,
        )
        .map(|_| ())
    })
}

async fn restart_capture_for_window(app_handle: &AppHandle) -> Result<(), String> {
    let window = app_handle
        .get_webview_window("main")
        .ok_or("Main window not found")?;
    let epoch = crate::capture::lifecycle_epoch();
    #[cfg(target_os = "windows")]
    if crate::native_glass::is_ready()
        && !crate::native_glass::is_windows_10()
        && WARMING.try_lock().is_err()
    {
        // Only the redundant request waits. Keep its original epoch in
        // case the window was hidden or summoned again during the wait.
        let _ = tokio::time::timeout(Duration::from_millis(16), WARMING.lock()).await;
    }
    start_capture(window, epoch, None)
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn get_settings(app_handle: AppHandle, state: State<'_, AppState>) -> Result<Settings, String> {
    let _guard = state.settings_lock.lock().map_err(|e| e.to_string())?;
    Ok(settings::load_settings(&app_handle))
}

#[tauri::command]
pub fn update_settings(
    app_handle: AppHandle,
    state: State<'_, AppState>,
    settings: Settings,
    old_settings: Option<Settings>,
) -> Result<Settings, String> {
    let _guard = state.settings_lock.lock().map_err(|e| e.to_string())?;

    let file = settings::load_settings(&app_handle);
    let old_settings = old_settings.unwrap_or(file);

    if old_settings.autostart != settings.autostart {
        eprintln!(
            "[FromZero] Autostart setting changed: {} -> {}",
            old_settings.autostart, settings.autostart
        );
        // Not saved then: the switch would show what Windows does not do.
        settings::apply_autostart_setting(&app_handle, settings.autostart)
            .map_err(|e| format!("无法更改开机自启动：{e}"))?;
    }

    // Register first, so if it fails, settings are not saved to disk.
    bind_shortcut(&app_handle, &settings.shortcut)?;

    // Compare and update capture FPS
    let mut settings = settings;
    settings.glass_settings.glass_fps = settings.glass_settings.glass_fps.clamp(15, 60);
    if old_settings.glass_settings.glass_fps != settings.glass_settings.glass_fps {
        let fps_clamped = settings.glass_settings.glass_fps as u32;
        crate::capture::CAPTURE_FPS.store(fps_clamped, std::sync::atomic::Ordering::Relaxed);
        if crate::capture::is_active() {
            let app_handle_clone = app_handle.clone();
            // Not tokio::spawn: this runs on the UI thread, outside the runtime,
            // where that panics, and a panic ends the program.
            tauri::async_runtime::spawn(async move {
                let _ = restart_capture_for_window(&app_handle_clone).await;
            });
        }
    }

    // With a slip in the file, the window's copies are the better ones.
    if let Some(file) = settings::load_intact(&app_handle) {
        settings.keep_from_file(file);
    }
    if let Err(e) = settings::save_settings(&app_handle, &settings) {
        // The window goes on showing the old ones, so they stay in use.
        let _ = bind_shortcut(&app_handle, &old_settings.shortcut);
        if old_settings.autostart != settings.autostart {
            let _ = settings::apply_autostart_setting(&app_handle, old_settings.autostart);
        }
        return Err(e);
    }

    if old_settings.custom_app_dirs != settings.custom_app_dirs {
        refresh_apps(app_handle, None, false, true);
    }

    Ok(settings)
}

/// Not on the UI thread: this writes two files just when the program that was
/// opened keeps the disk busy, and the hotkey would have to wait for that.
#[tauri::command(async)]
pub fn bump_recent_app(
    app_handle: AppHandle,
    state: State<'_, AppState>,
    path: String,
) -> Result<Settings, String> {
    // Also keeps the writes of two launches in order.
    let _guard = state.settings_lock.lock().map_err(|e| e.to_string())?;
    let usage = {
        let mut usage = state.usage.lock().unwrap_or_else(|e| e.into_inner());
        usage.record(&path, usage::now());
        // Searches wait for the lock, so not to be held while writing.
        usage.clone()
    };
    if let Err(e) = usage.save(&app_handle) {
        eprintln!("[FromZero] Failed to save app usage: {e}");
    }

    let mut settings = settings::load_settings(&app_handle);

    // Update chronological recent apps list (bump existing app to front)
    let recent_index = settings.recent_apps.iter().position(|p| p == &path);
    if let Some(idx) = recent_index {
        settings.recent_apps.remove(idx);
    }
    settings.recent_apps.insert(0, path);
    settings.recent_apps.truncate(16);

    settings::save_settings(&app_handle, &settings)?;
    Ok(settings)
}

/// Publish the allowlist and the search keys before exposing any rows to the UI.
/// Only the pointer swap holds the search lock, never scanning or disk I/O.
fn publish_apps(state: &AppState, apps: &[AppItem]) -> Arc<[AppItem]> {
    let index = AppIndex::new(apps);
    let items = Arc::clone(&index.items);
    *state.apps.lock().unwrap_or_else(|e| e.into_inner()) = index;
    items
}

/// The apps opened before keep their place on the home page and in searches
/// when their path has changed.
fn follow_moved_apps(app: &AppHandle, state: &AppState, apps: &[AppItem]) {
    let _guard = state
        .settings_lock
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut settings = settings::load_settings(app);
    let usage = || state.usage.lock().unwrap_or_else(|e| e.into_inner());
    let mut paths: Vec<_> = usage().paths().cloned().collect();
    paths.extend(settings.recent_apps.iter().cloned());
    // Not under the lock that searches wait for.
    let moved: std::collections::HashMap<_, _> = paths
        .into_iter()
        .filter_map(|old| {
            let new = indexer::moved_to(&old, apps)?.to_string();
            Some((old, new))
        })
        .collect();
    if moved.is_empty() {
        return;
    }
    let mut usage = usage();
    for (old, new) in &moved {
        usage.rename(old, new, usage::now());
    }
    let saved = usage.save(app);
    drop(usage);

    let mut recent: Vec<String> = Vec::new();
    for path in settings.recent_apps {
        let path = moved.get(&path).cloned().unwrap_or(path);
        if !recent.contains(&path) {
            recent.push(path);
        }
    }
    settings.recent_apps = recent;
    if let Err(e) = saved.and(settings::save_settings(app, &settings)) {
        eprintln!("[FromZero] Moved apps not saved: {e}");
    }
    let _ = app.emit("recent-apps", &settings.recent_apps);
}

/// On first run reuse the Start Menu already returned to the UI. A warm cache
/// or a settings change needs a fresh Start Menu scan as well. `quiet` is for
/// a refresh nobody waits for: it yields to everything else on the computer.
/// Without `libraries`, the portable programs on the other drives are kept as
/// they were, unless a drive has come since.
fn refresh_apps(app: AppHandle, menu: Option<Arc<[AppItem]>>, quiet: bool, libraries: bool) {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let _guard = state.refresh_lock.lock().unwrap_or_else(|e| e.into_inner());
        #[cfg(target_os = "windows")]
        let priority = quiet.then(crate::shell::BackgroundPriority::begin);
        #[cfg(not(target_os = "windows"))]
        let _ = quiet;
        let mut apps = match &menu {
            Some(items) => {
                // A settings rescan may already have replaced the initial menu.
                let index = state.apps.lock().unwrap_or_else(|e| e.into_inner());
                if !Arc::ptr_eq(items, &index.items) {
                    return;
                }
                drop(index);
                items.to_vec()
            }
            None => match indexer::scan_start_menu(&app) {
                Ok(items) => items,
                Err(error) => {
                    eprintln!("[FromZero] {error}. Keeping previous index.");
                    return;
                }
            },
        };
        let previous = {
            let index = state.apps.lock().unwrap_or_else(|e| e.into_inner());
            Arc::clone(&index.items)
        };
        if libraries || indexer::has_new_folder(&app) {
            indexer::scan_libraries(&app, &mut apps, &previous);
        } else {
            indexer::keep_libraries(&mut apps, &previous);
        }
        // Publishing takes the lock that searches wait for.
        #[cfg(target_os = "windows")]
        drop(priority);
        let changed = state
            .apps
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .items
            .as_ref()
            != apps;
        if changed || menu.is_some() {
            if let Err(error) = indexer::save_apps_cache(&app, &apps) {
                eprintln!("[FromZero] Failed to save app cache: {error}");
            }
        }
        if changed {
            let items = publish_apps(&state, &apps);
            follow_moved_apps(&app, &state, &apps);
            let _ = app.emit("apps-updated", &apps);
            indexer::remove_old_icons(&app, &apps);
            indexer::trigger_icon_extraction(app.clone(), items, menu.map_or(0, |m| m.len()));
        }
    });
}

/// Newly installed programs show up the next time the launcher is opened. The
/// Start Menu is quick to read; walking the other drives is not, so that waits
/// longer.
fn refresh_on_summon(app: &AppHandle) {
    const START_MENU: Duration = Duration::from_secs(30);
    const LIBRARIES: Duration = Duration::from_secs(6 * 60 * 60);
    let state = app.state::<AppState>();
    let mut scanned = state.scanned.lock().unwrap_or_else(|e| e.into_inner());
    let Some(last) = scanned.as_mut() else {
        return;
    };
    let now = Instant::now();
    if now - last.start_menu < START_MENU {
        return;
    }
    last.start_menu = now;
    let libraries = now - last.libraries >= LIBRARIES;
    if libraries {
        last.libraries = now;
    }
    refresh_apps(app.clone(), None, true, libraries);
}

#[tauri::command]
pub async fn scan_apps(app_handle: AppHandle) -> Result<Vec<AppItem>, String> {
    tokio::task::spawn_blocking(move || {
        let state = app_handle.state::<AppState>();
        let _guard = state.refresh_lock.lock().unwrap_or_else(|e| e.into_inner());
        let (apps, cold) = match indexer::load_apps_cache(&app_handle) {
            Some(cache) => (cache, false),
            None => {
                // Portable apps are still found without the Start Menu.
                let menu = indexer::scan_start_menu(&app_handle).unwrap_or_else(|error| {
                    eprintln!("[FromZero] {error}");
                    Vec::new()
                });
                (menu, true)
            }
        };
        let items = publish_apps(&state, &apps);
        indexer::trigger_icon_extraction(app_handle.clone(), Arc::clone(&items), 0);
        refresh_apps(app_handle.clone(), cold.then_some(items), !cold, true);
        let now = Instant::now();
        *state.scanned.lock().unwrap_or_else(|e| e.into_inner()) = Some(LastScan {
            start_menu: now,
            libraries: now,
        });
        apps
    })
    .await
    .map_err(|e| format!("App scan thread failed: {e}"))
}

#[tauri::command]
pub fn search_apps(
    query: String,
    limit: Option<usize>,
    state: State<'_, AppState>,
) -> Vec<AppItem> {
    let usage = state.usage.lock().unwrap_or_else(|e| e.into_inner());
    let now = usage::now();
    match state.apps.lock() {
        Ok(index) => index.search(&query, limit, |path| usage.rank(path, now)),
        Err(e) => {
            eprintln!("[FromZero] Apps lock poisoned: {}", e);
            Vec::new()
        }
    }
}

/// Opens something the way Explorer does. Can take as long as the user needs to
/// answer a question of Windows, so never on the UI thread.
fn shell_open(target: &str, directory: Option<&std::path::Path>) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    return crate::shell::open(target, directory).map_err(|e| e.message());
    #[cfg(not(target_os = "windows"))]
    {
        let _ = directory;
        open::that(target).map_err(|e| e.to_string())
    }
}

#[tauri::command]
pub async fn launch_app(path: String, state: State<'_, AppState>) -> Result<(), String> {
    let path = clean_path_str(path);
    let path_buf = std::path::PathBuf::from(&path);
    let is_file = !indexer::is_packaged(&path) && !crate::libraries::is_link(&path);
    if is_file && !path_buf.exists() {
        return Err("找不到这个程序，可能已经卸载".to_string());
    }

    // Security verification: Whitelist execution to only allow files in scanned apps cache
    let is_whitelisted = if let Ok(apps) = state.apps.lock() {
        apps.items.iter().any(|app| app.path == path)
    } else {
        false
    };

    if !is_whitelisted {
        return Err("这个程序不在应用列表里".to_string());
    }

    tokio::task::spawn_blocking(move || {
        // Direct .exe entries (custom-dir apps): launch with the exe's own
        // folder as the working directory — many portable games load assets
        // relative to CWD and crash when it points elsewhere. Shortcuts (.lnk)
        // keep using the shell so their embedded working directory applies.
        let is_exe = path_buf
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"));
        let folder = path_buf.parent().filter(|_| is_exe);
        #[cfg(target_os = "windows")]
        crate::shell::let_next_to_front();
        if let Some(folder) = folder {
            #[cfg(target_os = "windows")]
            crate::environment::follow();
            match std::process::Command::new(&path_buf)
                .current_dir(folder)
                .spawn()
            {
                Ok(_) => return Ok(()),
                // e.g. os error 740 (elevation required) — fall back to the
                // shell, which handles the UAC prompt.
                Err(e) => {
                    eprintln!("[FromZero] Direct spawn failed ({e}), falling back to shell open")
                }
            }
        }
        shell_open(&path, folder)
    })
    .await
    .map_err(|e| format!("Launch thread failed: {}", e))?
}

#[tauri::command]
pub async fn open_folder(path: String) -> Result<(), String> {
    // Clean and translate Unix-style folder paths to Windows paths
    let mut resolved = path.replace('/', "\\");

    // Resolve Windows system drive dynamically instead of hardcoding C:
    let system_drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_string());

    if resolved == "\\" {
        resolved = format!("{}\\", system_drive);
    } else if resolved.starts_with('\\') && !resolved.starts_with("\\\\") {
        // e.g. "/Windows" -> "C:\Windows"
        resolved = format!("{}{}", system_drive, resolved);
    }

    let path_buf = std::path::PathBuf::from(&resolved);
    // Security restriction: reject network/share (UNC) paths, matching the
    // boundary enforced by list_directory/get_file_preview/open_file.
    if !is_safe_path(&path_buf) {
        return Err(crate::preview::NOT_LOCAL.to_string());
    }
    tokio::task::spawn_blocking(move || {
        let path_buf =
            real_path(&path_buf).map_err(|e| crate::preview::read_error(&e, "没有这个文件夹"))?;
        if !is_safe_path(&path_buf) {
            return Err(crate::preview::NOT_LOCAL.to_string());
        }

        // Security restriction: Force path to be a directory, preventing EXE execution
        if !path_buf.is_dir() {
            return Err("这不是文件夹".to_string());
        }

        let folder = clean_path_str(path_buf.to_string_lossy().into_owned());
        shell_open(&folder, None)
    })
    .await
    .map_err(|e| format!("Open thread failed: {}", e))?
}

/// Opens Explorer on the folder of a file or folder, with that one selected.
#[tauri::command]
pub async fn show_in_folder(path: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        let path = crate::preview::resolve_preview_path(&path, &is_safe_path)?;
        let path = clean_path_str(path.to_string_lossy().into_owned());
        #[cfg(target_os = "windows")]
        return crate::shell::show_in_folder(path.as_ref()).map_err(|e| e.message());
        #[cfg(not(target_os = "windows"))]
        shell_open(&path, None)
    })
    .await
    .map_err(|e| format!("Open thread failed: {}", e))?
}

#[tauri::command]
pub async fn open_search(url: String) -> Result<(), String> {
    // Security restriction: Only allow standard HTTP/HTTPS schemes to prevent protocol handler abuses
    let trimmed = url.trim();
    let lower = trimmed.to_lowercase();
    if !lower.starts_with("http://") && !lower.starts_with("https://") {
        return Err(
            "Security Error: Only http:// and https:// URL protocol schemas are allowed"
                .to_string(),
        );
    }
    let url = trimmed.to_string();
    tokio::task::spawn_blocking(move || shell_open(&url, None))
        .await
        .map_err(|e| format!("Open thread failed: {}", e))?
}

#[tauri::command]
pub fn execute_sys_command(app: AppHandle, command: String) -> Result<(), String> {
    let window = app
        .get_webview_window("main")
        .ok_or("Main window not found")?;
    let is_visible = window.is_visible().map_err(|e| e.to_string())?;
    if !is_visible {
        return Err("安全限制: 窗口不可见时无法执行系统命令。".to_string());
    }

    let sys_root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
    let rundll_path = format!("{}\\{}", sys_root, "System32\\rundll32.exe");
    let shutdown_path = format!("{}\\{}", sys_root, "System32\\shutdown.exe");

    match command.as_str() {
        "lock" => {
            std::process::Command::new(rundll_path)
                .args(["user32.dll,LockWorkStation"])
                .spawn()
                .map_err(|e| e.to_string())?;
        }
        "sleep" => {
            // In a thread, as it returns when the computer wakes up.
            #[cfg(target_os = "windows")]
            {
                let window = window.hwnd().map_err(|e| e.to_string())?.0 as isize;
                std::thread::spawn(move || {
                    if let Err(error) = crate::shell::sleep(window) {
                        eprintln!("[FromZero] ✗ Failed to put the computer to sleep: {error}");
                    }
                });
            }
        }
        "shutdown" => {
            std::process::Command::new(shutdown_path)
                .args(["/s", "/t", "0"])
                .spawn()
                .map_err(|e| e.to_string())?;
        }
        "restart" => {
            std::process::Command::new(shutdown_path)
                .args(["/r", "/t", "0"])
                .spawn()
                .map_err(|e| e.to_string())?;
        }
        _ => return Err("Unknown system command".to_string()),
    }
    Ok(())
}

/// Where the window goes to be centred on a screen, in physical pixels. `size`
/// is what the window will have there: its own scaled from one screen to the
/// other.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn centered(screen: (i32, i32, u32, u32), size: (u32, u32)) -> (i32, i32) {
    let (x, y, w, h) = screen;
    (
        x + (w as i32 - size.0 as i32) / 2,
        y + (h as i32 - size.1 as i32) / 2,
    )
}

/// Move the hidden window to the middle of the screen the mouse is on, also
/// where that screen has another resolution than last time.
#[cfg(target_os = "windows")]
fn follow_mouse(window: &tauri::WebviewWindow) {
    if window.is_visible().unwrap_or(true) {
        return;
    }
    let screens = || -> tauri::Result<_> {
        let from = window.current_monitor()?;
        // The WebGL glass captures the primary screen only, where the window
        // opens.
        let to = if crate::native_glass::is_ready() {
            let mouse = window.cursor_position()?;
            window.monitor_from_point(mouse.x, mouse.y)?
        } else {
            from.clone()
        };
        Ok((from, to, window.outer_position()?, window.outer_size()?))
    };
    let Ok((from, Some(to), position, size)) = screens() else {
        return;
    };
    let scale = match &from {
        Some(from) if from.position() != to.position() => to.scale_factor() / from.scale_factor(),
        _ => 1.0,
    };
    let size = size.to_logical::<f64>(1.0).to_physical::<u32>(scale);
    // Without the taskbar, as Tauri centres the window at the start.
    let area = to.work_area();
    let screen = (
        area.position.x,
        area.position.y,
        area.size.width,
        area.size.height,
    );
    let (x, y) = centered(screen, (size.width, size.height));
    if (x, y) != (position.x, position.y) {
        let _ = window.set_position(tauri::PhysicalPosition::new(x, y));
    }
}

/// Show the main window and force it to the foreground. `set_focus` alone is
/// often ignored by Windows' foreground-lock policy when the request comes
/// from a background process (tray click, single-instance signal, hotkey).
pub fn show_and_focus_window(window: &tauri::WebviewWindow) {
    #[cfg(target_os = "windows")]
    let was_low = {
        // Not where it lasts: Windows sometimes takes half a second for this.
        if crate::native_glass::is_windows_10() && !window.is_visible().unwrap_or(false) {
            crate::exclude_from_capture(window);
        }
        let was_low = crate::idle::wake(window);
        follow_mouse(window);
        crate::text_size::follow(window);
        if !window.is_visible().unwrap_or(false) {
            crate::native_glass::summoned(window);
        }
        was_low
    };
    // Take the epoch before show(): even a hide during activation must
    // invalidate the queued start. Only the worker waits for the signal.
    let epoch = crate::capture::lifecycle_epoch();
    let (shown, signal) = std::sync::mpsc::channel();
    let prepare = || drop(start_capture(window.clone(), epoch, Some(signal)));
    #[cfg(target_os = "windows")]
    let show_first = !was_low && crate::native_glass::first_capture_pending();
    #[cfg(not(target_os = "windows"))]
    let show_first = false;
    if show_first {
        // Avoid competing with the initial show soon after startup.
        let _ = window.show();
        prepare();
    } else {
        // After a low-memory rest, overlap the inactive pool setup with
        // WebView2 paging back in, even on the very first tray summon.
        // StartCapture still waits for the signal and the focus checks.
        prepare();
        let _ = window.show();
    }
    // Let the capture worker run as soon as Windows has actually given
    // us the keyboard. The send below still covers an already-focused
    // window, missed notification, or focus that Windows initially refused.
    #[cfg(target_os = "windows")]
    let shown = {
        let sender = Arc::new(shown);
        if !show_first {
            crate::native_glass::signal_on_focus(&sender);
        }
        sender
    };
    let _ = window.set_focus();
    refresh_on_summon(window.app_handle());
    #[cfg(target_os = "windows")]
    if let Ok(hwnd) = window.hwnd() {
        // SAFETY: plain call on the launcher's own window.
        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(hwnd) };
    }

    let _ = shown.send(());
}

/// Hides the launcher once another window has taken its place in front. The page
/// alone cannot tell: summoned again a moment ago, it may not know yet.
#[tauri::command]
pub fn hide_if_left(window: tauri::WebviewWindow) {
    #[cfg(target_os = "windows")]
    {
        // SAFETY: takes nothing.
        let front = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
        if window.hwnd().is_ok_and(|own| own.0 == front.0) {
            return;
        }
    }
    let _ = window.hide();
}

fn toggle_window_visibility(window: &tauri::WebviewWindow) {
    let is_visible = window.is_visible().unwrap_or(false);
    let is_focused = window.is_focused().unwrap_or(false);
    // Shown without the keyboard, it must not stay on top of everything.
    #[cfg(target_os = "windows")]
    let is_focused = is_focused || crate::summon::refused();
    if is_visible && is_focused {
        let _ = window.hide();
    } else {
        show_and_focus_window(window);
        #[cfg(target_os = "windows")]
        crate::summon::watch(window, is_visible);
    }
}

/// The hotkey the user chose and the one that works right now. They differ
/// while another program holds the chosen one.
#[derive(Default, Clone, Debug, PartialEq, serde::Serialize)]
pub struct ShortcutStatus {
    pub wanted: String,
    pub active: Option<String>,
}

const FALLBACK_SHORTCUT: &str = "Ctrl+Shift+Space";

#[tauri::command]
pub fn shortcut_status(state: State<'_, AppState>) -> ShortcutStatus {
    let status = state.shortcut.lock().unwrap_or_else(|e| e.into_inner());
    status.clone()
}

/// Whether the settings wait for the user to press a new hotkey.
static RECORDING: AtomicBool = AtomicBool::new(false);

#[tauri::command]
pub fn record_shortcut(on: bool) {
    RECORDING.store(on, Ordering::Relaxed);
}

impl ShortcutStatus {
    fn works(&self) -> bool {
        self.active.as_ref() == Some(&self.wanted)
    }

    /// What to do about a hotkey that does not work, for the tray icon.
    pub fn tray_tooltip(&self) -> String {
        let hint = match &self.active {
            Some(active) if *active == self.wanted => "单击呼出，右键菜单".to_string(),
            Some(active) => format!("{} 被占用，用 {active} 呼出", self.wanted),
            None => format!("{} 被占用，单击呼出", self.wanted),
        };
        format!("FromZero Launcher — {}", hint.replace("Super+", "Win+"))
    }

    /// Switch to `new`. If `register` (which releases the previous binding)
    /// refuses it, keep a working hotkey: the one bound until now, or else the
    /// fallback. That is an error only if the user just picked `new`; a saved
    /// choice that is taken for now stays the choice.
    fn switch_to(
        &self,
        new: &str,
        mut register: impl FnMut(&str) -> Result<(), String>,
    ) -> (Self, Result<(), String>) {
        let status = |wanted: &str, active: Option<&str>| Self {
            wanted: wanted.to_string(),
            active: active.map(str::to_string),
        };
        if self.active.as_deref() == Some(new) {
            return (status(new, Some(new)), Ok(()));
        }
        let Err(error) = register(new) else {
            return (status(new, Some(new)), Ok(()));
        };
        let active = [self.active.as_deref(), Some(FALLBACK_SHORTCUT)]
            .into_iter()
            .flatten()
            .find(|shortcut| register(shortcut).is_ok());
        if self.wanted == new {
            (status(new, active), Ok(()))
        } else {
            (status(&self.wanted, active), Err(error))
        }
    }
}

/// Bind the saved shortcut at start. While another program holds it the
/// fallback works instead; the setting stays, and is tried again now and then.
pub fn bind_saved_shortcut(app: &AppHandle, saved: &str) {
    let state = app.state::<AppState>();
    let mut status = state.shortcut.lock().unwrap_or_else(|e| e.into_inner());
    status.wanted = saved.to_string();
    drop(status);
    let _ = bind_shortcut(app, saved);
}

fn bind_shortcut(app: &AppHandle, shortcut: &str) -> Result<(), String> {
    let state = app.state::<AppState>();
    let mut status = state.shortcut.lock().unwrap_or_else(|e| e.into_inner());
    let (new, result) = status.switch_to(shortcut, |s| register_shortcut_internal(app, s, true));
    if new != *status {
        set_shortcut_status(&state, &mut status, new);
    }
    wait_for_wanted_shortcut(app, &status);
    result
}

fn set_shortcut_status(state: &AppState, status: &mut ShortcutStatus, new: ShortcutStatus) {
    if let Some(tray) = state
        .tray
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
    {
        let _ = tray.set_tooltip(Some(new.tray_tooltip()));
    }
    *status = new;
}

/// While another program holds the chosen shortcut, look now and then whether
/// it has been closed.
fn wait_for_wanted_shortcut(app: &AppHandle, status: &ShortcutStatus) {
    use std::sync::atomic::AtomicBool;
    use tauri_plugin_global_shortcut::Shortcut;
    static WAITING: AtomicBool = AtomicBool::new(false);
    // A shortcut the settings file has wrong stays wrong.
    if status.works()
        || status.wanted.parse::<Shortcut>().is_err()
        || WAITING.swap(true, Ordering::Relaxed)
    {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(10));
        let (tx, rx) = std::sync::mpsc::channel();
        let own_app = app.clone();
        let _ = app.run_on_main_thread(move || {
            let done = take_wanted_shortcut(&own_app);
            if done {
                WAITING.store(false, Ordering::Relaxed);
            }
            let _ = tx.send(done);
        });
        if rx.recv() != Ok(false) {
            return;
        }
    });
}

/// Whether the chosen shortcut works now. The one used instead is only given
/// up once it does.
fn take_wanted_shortcut(app: &AppHandle) -> bool {
    use tauri_plugin_global_shortcut::GlobalShortcutExt;
    let state = app.state::<AppState>();
    let mut status = state.shortcut.lock().unwrap_or_else(|e| e.into_inner());
    if status.works() {
        return true;
    }
    if register_shortcut_internal(app, &status.wanted, false).is_err() {
        return false;
    }
    if let Some(other) = status.active.as_deref() {
        let _ = app.global_shortcut().unregister(other);
    }
    let new = ShortcutStatus {
        wanted: status.wanted.clone(),
        active: Some(status.wanted.clone()),
    };
    set_shortcut_status(&state, &mut status, new);
    drop(status);
    let _ = app.emit("shortcut-works", ());
    true
}

/// `release` gives up every other shortcut first.
fn register_shortcut_internal(
    app_handle: &AppHandle,
    shortcut_str: &str,
    release: bool,
) -> Result<(), String> {
    use std::str::FromStr;
    use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};

    // Parse FIRST, before touching any existing registration, so an invalid
    // shortcut string leaves the currently-bound hotkey untouched.
    let shortcut = Shortcut::from_str(shortcut_str)
        .map_err(|e| format!("Invalid shortcut format '{}': {}", shortcut_str, e))?;

    // Only now that we have a valid shortcut do we release the old binding and
    // attempt to bind the new one. This keeps the function single-purpose:
    // it either ends with exactly the target shortcut bound (Ok), or it
    // reports an error to the caller, who owns the fallback/rollback policy.
    if release {
        let _ = app_handle.global_shortcut().unregister_all();
    }
    // Defensively unregister the target shortcut specifically: unregister_all()
    // does not always evict an identical combo from the underlying manager, which
    // otherwise surfaces as "HotKey already registered" when re-binding the same
    // key (e.g. switching back to a previously-used shortcut). Ignore the error
    // raised when it simply wasn't registered.
    let _ = app_handle.global_shortcut().unregister(shortcut);

    let name = shortcut_str.to_string();
    match app_handle
        .global_shortcut()
        .on_shortcut(shortcut, move |app, _shortcut, event| {
            if let tauri_plugin_global_shortcut::ShortcutState::Pressed = event.state {
                if let Some(window) = app.get_webview_window("main") {
                    // A registered hotkey never reaches the page as a key.
                    // Pressed for a recording, it must not hide the launcher.
                    let recording = RECORDING.load(Ordering::Relaxed);
                    if recording && window.is_focused().unwrap_or(false) {
                        let _ = window.emit("shortcut-pressed", &name);
                    } else {
                        toggle_window_visibility(&window);
                    }
                }
            }
        }) {
        Ok(()) => {
            eprintln!(
                "[FromZero] ✓ Shortcut '{}' registered successfully",
                shortcut_str
            );
            Ok(())
        }
        Err(e) => {
            eprintln!(
                "[FromZero] ✗ Failed to register shortcut '{}': {}",
                shortcut_str, e
            );
            Err(format!("{shortcut_str} 被占用，请换一个"))
        }
    }
}

#[tauri::command]
pub fn debug_log(_msg: String) {
    #[cfg(debug_assertions)]
    println!("[Frontend-Debug] {}", _msg);
}

// =============================================
// File Explorer Commands
// =============================================

#[derive(serde::Serialize, Clone, Debug)]
pub struct FileItem {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub extension: String,
    pub modified: u64,
}

// FilePreview lives in crate::preview — single source of truth for IPC shape.
pub use crate::preview::FilePreview;

fn is_safe_path(path: &std::path::Path) -> bool {
    if let Some(path_str) = path.to_str() {
        let normalized = path_str.replace('/', "\\");
        if normalized.starts_with(r"\\") {
            let normalized_upper = normalized.to_ascii_uppercase();
            // Reject UNC network/share paths (\\server\share and \\?\UNC\...).
            if normalized_upper.starts_with(r"\\?\UNC\") {
                return false;
            }
            // Reject the device namespace (\\.\PhysicalDrive0, \\.\PIPE\..., etc.).
            // These are not regular filesystem paths and must never be opened.
            if normalized.starts_with(r"\\.\") {
                return false;
            }
            // Allow only the \\?\ extended-length prefix for normal local paths;
            // anything else under \\ (i.e. a bare \\server\share) is rejected.
            if !normalized.starts_with(r"\\?\") {
                return false;
            }
            // Under the extended namespace, accept only a conventional local
            // drive path (\\?\C:\...). This rejects GLOBALROOT, Volume GUID and
            // other device namespaces that are not normal user files.
            let local = normalized.as_bytes().get(4..);
            if !matches!(
                local,
                Some([drive, b':', b'\\', ..]) if drive.is_ascii_alphabetic()
            ) {
                return false;
            }
        }
    }
    true
}

pub fn clean_path_str(path: String) -> String {
    if let Some(stripped) = path.strip_prefix(r"\\?\") {
        stripped.to_string()
    } else {
        path
    }
}

/// Where a path leads: no `..`, no links.
pub fn real_path(path: &std::path::Path) -> std::io::Result<std::path::PathBuf> {
    path.canonicalize()
        .or_else(|error| path_as_written(path, error))
}

/// RAM disks such as those of ImDisk and OSFMount do not tell Windows' mount
/// manager about their letter. Windows can read every file there, but fails to
/// say where it is. The `error` stays for anything else: files that are gone,
/// drives on the network, and `..` or "a.exe.", which stand for another name.
fn path_as_written(
    path: &std::path::Path,
    error: std::io::Error,
) -> std::io::Result<std::path::PathBuf> {
    use std::path::Component;
    let plain = path.components().all(|part| match part {
        Component::Normal(name) => !name.to_string_lossy().ends_with(['.', ' ']),
        Component::ParentDir | Component::CurDir => false,
        _ => true,
    });
    if plain && indexer::on_local_drive(path) && path.exists() {
        Ok(path.components().collect())
    } else {
        Err(error)
    }
}

/// Read each entry once, before building paths or formatting result metadata.
/// None for what Explorer does not show either.
pub fn visible_entry(entry: &std::fs::DirEntry) -> Option<(String, std::fs::Metadata)> {
    visible_or_typed(entry, "")
}

/// Also a hidden entry (AppData), once the start of its name is `typed`, in
/// lowercase.
fn visible_or_typed(entry: &std::fs::DirEntry, typed: &str) -> Option<(String, std::fs::Metadata)> {
    let name = entry.file_name().to_string_lossy().into_owned();
    if name.starts_with('$') {
        return None;
    }
    let asked_for = !typed.is_empty() && name.to_lowercase().starts_with(typed);
    let metadata = entry.metadata().ok()?;
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::MetadataExt;
        const HIDDEN: u32 = 0x2;
        const SYSTEM: u32 = 0x4;
        let attributes = metadata.file_attributes();
        if attributes & SYSTEM != 0 || attributes & HIDDEN != 0 && !asked_for {
            return None;
        }
    }
    #[cfg(not(target_os = "windows"))]
    if name.starts_with('.') && !asked_for {
        return None;
    }
    Some((name, metadata))
}

/// Links, junctions included. Directory listings and previews show them;
/// recursion never follows them, so it cannot loop. Not every reparse point is
/// a link: the files and folders of OneDrive are reparse points too.
pub fn is_link(metadata: &std::fs::Metadata) -> bool {
    metadata.file_type().is_symlink()
}

/// Folders, and links to them: what was moved to another drive with a junction
/// is still a folder to the user, and to Explorer. Does not look where the link
/// leads, which can take long.
pub fn is_folder(kind: std::fs::FileType) -> bool {
    #[cfg(target_os = "windows")]
    let link = std::os::windows::fs::FileTypeExt::is_symlink_dir(&kind);
    #[cfg(not(target_os = "windows"))]
    let link = false;
    kind.is_dir() || link
}

fn file_item(name: String, path: std::path::PathBuf, facts: Facts) -> FileItem {
    let is_dir = facts.is_dir;
    let size = if is_dir { 0 } else { facts.size };
    let extension = if is_dir {
        String::new()
    } else {
        path.extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    };
    let modified = facts
        .modified
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    FileItem {
        name,
        path: clean_path_str(path.to_string_lossy().to_string()),
        is_dir,
        size,
        extension,
        modified,
    }
}

/// Directories to skip during recursive file search. Browsing shows them.
pub const IGNORED_DIRS: &[&str] = &[
    "node_modules",
    ".git",
    ".svn",
    ".hg",
    "__pycache__",
    ".cache",
    "AppData",
    "$Recycle.Bin",
    "System Volume Information",
    ".vs",
    ".idea",
    "target",
    "dist",
    "build",
    ".next",
];

// The launcher has one search box. A new query invalidates both directory
// listings and recursive searches, including work queued on the blocking pool.
#[derive(Clone)]
struct SearchToken {
    epoch: Arc<AtomicU64>,
    started: u64,
}

impl SearchToken {
    fn new(epoch: &Arc<AtomicU64>) -> Self {
        Self {
            epoch: Arc::clone(epoch),
            started: epoch.load(Ordering::Relaxed),
        }
    }

    fn cancelled(&self) -> bool {
        self.started != self.epoch.load(Ordering::Relaxed)
    }
}

#[tauri::command]
pub fn cancel_file_search(state: State<'_, AppState>) {
    state.search_epoch.fetch_add(1, Ordering::Relaxed);
}

/// Fills in variables such as %APPDATA% and %USERPROFILE%. Unknown ones stay.
#[tauri::command]
pub fn expand_variables(text: String) -> String {
    let mut out = String::new();
    let mut rest = text.as_str();
    while let Some((before, after)) = rest.split_once('%') {
        let value = after
            .split_once('%')
            .and_then(|(name, next)| Some((std::env::var(name).ok()?, next)));
        out.push_str(before);
        match value {
            Some((value, next)) => {
                out.push_str(&value);
                rest = next;
            }
            None => {
                out.push('%');
                rest = after;
            }
        }
    }
    out + rest
}

/// More than anyone scrolls through; the page says how many are left out.
const MAX_LISTED: usize = 200;

/// The first files of a folder, and how many `more` there are.
#[derive(serde::Serialize, Default)]
pub struct Listing {
    files: Vec<FileItem>,
    more: usize,
}

#[tauri::command]
pub async fn list_directory(
    path: String,
    search_term: String,
    state: State<'_, AppState>,
) -> Result<Listing, String> {
    let token = SearchToken::new(&state.search_epoch);
    tokio::task::spawn_blocking(move || list_directory_sync(&path, &search_term, &token))
        .await
        .map_err(|e| format!("Directory listing thread failed: {}", e))?
}

fn list_directory_sync(
    path: &str,
    search_term: &str,
    token: &SearchToken,
) -> Result<Listing, String> {
    if token.cancelled() {
        return Ok(Listing::default());
    }
    let dir_path = std::path::PathBuf::from(path);
    if !is_safe_path(&dir_path) {
        return Err(crate::preview::NOT_LOCAL.to_string());
    }
    // Canonicalize to resolve .. and symlinks for security
    let dir_path =
        real_path(&dir_path).map_err(|e| crate::preview::read_error(&e, "没有这个文件夹"))?;
    if !is_safe_path(&dir_path) {
        return Err(crate::preview::NOT_LOCAL.to_string());
    }
    if !dir_path.is_dir() {
        return Err("这不是文件夹".to_string());
    }

    let mut items: Vec<FileItem> = Vec::new();

    // A typed filter should select a matching child, never "..".
    if search_term.is_empty() {
        if let Some(parent) = dir_path.parent() {
            items.push(FileItem {
                name: "..".to_string(),
                path: clean_path_str(parent.to_string_lossy().into_owned()),
                is_dir: true,
                size: 0,
                extension: String::new(),
                modified: 0,
            });
        }
    }
    let entries = std::fs::read_dir(&dir_path)
        .map_err(|e| crate::preview::read_error(&e, "没有这个文件夹"))?;
    let search_lower = search_term.to_lowercase();
    // Keep only the first page, even in directories with thousands of entries.
    // Position is the stable tie-breaker for names differing only in case.
    let mut page = BTreeMap::new();
    let mut more = 0;
    for (position, entry) in entries.flatten().enumerate() {
        if token.cancelled() {
            return Ok(Listing::default());
        }
        let Some((name, metadata)) = visible_or_typed(&entry, &search_lower) else {
            continue;
        };
        let lower = name.to_lowercase();
        if !lower.contains(&search_lower) {
            continue;
        }
        // The exact name, then those that start with what was typed.
        let rank = if lower == search_lower {
            0
        } else {
            2 - u8::from(lower.starts_with(&search_lower))
        };
        let is_file = !is_folder(metadata.file_type());
        let key = (rank, is_file, Name::new(&name), position);
        if page.len() == MAX_LISTED {
            more += 1;
            if page.last_key_value().is_some_and(|(last, _)| key >= *last) {
                continue;
            }
            page.pop_last();
        }
        page.insert(key, file_item(name, entry.path(), Facts::from(&metadata)));
    }
    items.extend(page.into_values());
    Ok(Listing { files: items, more })
}

/// Files whose name fits the query, best first. `complete` is false while the
/// folders are still being read. Asking again `after` that stage then gives the
/// next better answer, with `wait` the final one.
#[derive(serde::Serialize)]
pub struct FoundFiles {
    files: Vec<FileItem>,
    complete: bool,
    stage: Stage,
}

#[tauri::command]
pub async fn search_files(
    app: AppHandle,
    query: String,
    is_inline: Option<bool>,
    wait: Option<bool>,
    after: Option<Stage>,
    state: State<'_, AppState>,
) -> Result<FoundFiles, String> {
    let is_inline = is_inline.unwrap_or(false);
    let after = if wait == Some(true) {
        Some(Stage::Near)
    } else {
        after
    };
    let token = SearchToken::new(&state.search_epoch);
    tokio::task::spawn_blocking(move || {
        let walk = {
            let state = app.state::<AppState>();
            let mut kept = state.walk.lock().unwrap_or_else(|e| e.into_inner());
            // The user has just left: what is read now would be old the next time.
            if token.cancelled() {
                return Ok(FoundFiles {
                    files: Vec::new(),
                    complete: true,
                    stage: Stage::Done,
                });
            }
            // One kind at a time: the other would read the same folders beside it.
            let (_, walk) = match kept.take() {
                Some(walk) if walk.0 == is_inline => kept.insert(walk),
                _ => kept.insert((is_inline, {
                    let mut roots = user_folders(&app);
                    if !is_inline {
                        let drives = indexer::secondary_drives(true);
                        roots.extend(drives.into_iter().map(Into::into));
                    }
                    let time = Duration::from_secs(if is_inline { 5 } else { 30 });
                    Walk::start(roots, time)
                })),
            };
            Arc::clone(walk)
        };
        let (found, stage) = walk.search(&query, MAX_FILE_RESULTS, after, || token.cancelled());
        let files = found
            .into_iter()
            .map(|file| file_item(file.name, file.path, file.facts))
            .collect();
        Ok(FoundFiles {
            files,
            complete: matches!(stage, Stage::Done | Stage::Limited),
            stage,
        })
    })
    .await
    .map_err(|e| format!("Search thread failed: {}", e))?
}

/// The next search reads the folders again: files may have changed while the
/// launcher was away. Also gives the memory back.
pub fn forget_files(app: &AppHandle) {
    let state = app.state::<AppState>();
    let mut kept = state.walk.lock().unwrap_or_else(|e| e.into_inner());
    // A search that has not begun to read must not begin after this.
    state.search_epoch.fetch_add(1, Ordering::Relaxed);
    *kept = None;
}

/// Desktop, Documents, Downloads, Pictures, Music and Videos, where Windows has
/// them now: OneDrive's backup and the user can move them.
fn user_folders(app: &AppHandle) -> Vec<std::path::PathBuf> {
    let paths = app.path();
    [
        paths.desktop_dir(),
        paths.document_dir(),
        paths.download_dir(),
        paths.picture_dir(),
        paths.audio_dir(),
        paths.video_dir(),
    ]
    .into_iter()
    .flatten()
    .filter(|folder| is_safe_path(folder))
    .collect()
}

const MAX_FILE_RESULTS: usize = 30;

#[tauri::command]
pub async fn get_file_preview(app: AppHandle, path: String) -> Result<FilePreview, String> {
    tokio::task::spawn_blocking(move || {
        let file_path = crate::preview::resolve_preview_path(&path, &is_safe_path)?;
        let preview =
            crate::preview::build_preview(&file_path, &|entry| visible_entry(entry).is_none())?;
        crate::preview::allow_media(&app.asset_protocol_scope(), &file_path, &preview);
        Ok(preview)
    })
    .await
    .map_err(|e| format!("Preview thread failed: {}", e))?
}

/// Read a small/medium file as raw bytes for WebView-safe preview (PDF blob).
/// Edge/WebView2 blocks embedding `asset.localhost` PDFs in iframes; the frontend
/// loads these bytes into a `blob:` URL instead. Sent as they are: as JSON
/// every byte would become a number in a text.
#[tauri::command]
pub async fn read_preview_bytes(path: String) -> Result<tauri::ipc::Response, String> {
    tokio::task::spawn_blocking(move || {
        let file_path = crate::preview::resolve_preview_path(&path, &is_safe_path)?;
        crate::preview::read_preview_bytes(&file_path).map(tauri::ipc::Response::new)
    })
    .await
    .map_err(|e| format!("Preview bytes thread failed: {}", e))?
}

/// A program file as it was when the user was asked about it.
#[derive(Clone, Debug, PartialEq)]
pub struct Program {
    path: String,
    size: u64,
    modified: Option<std::time::SystemTime>,
}

#[derive(Debug, PartialEq)]
enum OpenRule {
    /// A document: its own application opens it.
    Open,
    /// Programs and links people open every day, such as a downloaded
    /// installer: run after the user has confirmed.
    Confirm,
    /// Scripts and system files that run code at a double click but are hardly
    /// ever meant to be run from a search box.
    Refuse,
}

fn open_rule(extension: &str) -> OpenRule {
    const CONFIRM: &[&str] = &["exe", "msi", "bat", "cmd", "lnk", "url", "jar"];
    const REFUSE: &[&str] = &[
        "ps1",
        "ps2",
        "psc1",
        "psc2",
        "vbs",
        "vbe",
        "vbscript",
        "wsf",
        "wsh",
        "ws",
        "msp",
        "mst",
        "scr",
        "com",
        "pif",
        "hta",
        "js",
        "jse",
        "msc",
        "cpl",
        "reg",
        "scf",
        "inf",
        "gadget",
        "appref-ms",
        "application",
    ];
    if CONFIRM.contains(&extension) {
        OpenRule::Confirm
    } else if REFUSE.contains(&extension) {
        OpenRule::Refuse
    } else {
        OpenRule::Open
    }
}

/// Whether `program` may run now. The first request only remembers it; the
/// confirmation counts for that very file, unchanged, and once.
fn confirm_program(pending: &mut Option<Program>, program: Program, confirmed: bool) -> bool {
    let asked = pending.take();
    if confirmed && asked.as_ref() == Some(&program) {
        return true;
    }
    *pending = Some(program);
    false
}

/// Opens a file found by search or browsing. Returns false, having opened
/// nothing, if it is a program the user has to confirm first: then the page
/// asks, and calls again with `confirmed`.
#[tauri::command]
pub async fn open_file(app: AppHandle, path: String, confirmed: bool) -> Result<bool, String> {
    tokio::task::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let file_path = crate::preview::resolve_preview_path(&path, &is_safe_path)?;
        let path_clean = clean_path_str(file_path.to_string_lossy().to_string());
        let metadata = file_path.metadata().map_err(|e| e.to_string())?;

        let ext = file_path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let rule = open_rule(&ext);
        if rule != OpenRule::Open && !is_known_app(&state, &path_clean) {
            if rule == OpenRule::Refuse {
                return Err(format!("不能从这里运行 .{ext} 文件"));
            }
            let program = Program {
                path: path_clean.clone(),
                size: metadata.len(),
                modified: metadata.modified().ok(),
            };
            let mut pending = state
                .pending_program
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if !confirm_program(&mut pending, program, confirmed) {
                return Ok(false);
            }
        }

        // Through the shell, like a double click in Explorer: Windows still
        // warns about files from the internet and asks for administrator
        // rights, and a script starts in its own folder.
        shell_open(&path_clean, std::path::Path::new(&path_clean).parent())?;
        Ok(true)
    })
    .await
    .map_err(|e| format!("Open thread failed: {}", e))?
}

/// Whether the file is one of the apps in the list, or what one of its
/// shortcuts points to.
fn is_known_app(state: &AppState, path_clean: &str) -> bool {
    let apps = {
        let index = state.apps.lock().unwrap_or_else(|e| e.into_inner());
        Arc::clone(&index.items)
    };
    let resolve = |path: &str| {
        // One on a computer that is off would hold up every other for a long time.
        let full = (!indexer::on_network(path)).then(|| std::path::Path::new(path).canonicalize());
        match full {
            Some(Ok(full)) => clean_path_str(full.to_string_lossy().to_string()),
            _ => clean_path_str(path.to_string()),
        }
    };
    apps.iter().any(|app| {
        resolve(&app.path).eq_ignore_ascii_case(path_clean)
            || resolve(&app.target).eq_ignore_ascii_case(path_clean)
    })
}

#[tauri::command]
pub async fn start_bg_capture(app: AppHandle) -> Result<(), String> {
    restart_capture_for_window(&app).await
}

/// The page lost the focus, or wants to `restart` a capture that hangs. A
/// request that arrives after the window was summoned again is out of date: it
/// would stop the new capture, and the glass would stay flat.
#[tauri::command]
pub async fn stop_bg_capture(app: AppHandle, restart: Option<bool>) -> Result<(), String> {
    let in_use = app.get_webview_window("main").is_some_and(|window| {
        window.is_visible().unwrap_or(false) && window.is_focused().unwrap_or(false)
    });
    if in_use && restart != Some(true) {
        return Ok(());
    }
    tokio::task::spawn_blocking(|| {
        crate::capture::stop();
    })
    .await
    .map_err(|e| e.to_string())
}

/// The page confirms it received the zero-copy frame buffer with this id;
/// from now on the capture thread writes frames there.
#[tauri::command]
pub fn ack_shared_frame_buffer(id: u32) {
    crate::shared_frame::acknowledge(id);
}

/// The page has registered its shared-buffer listener and wants a buffer.
#[tauri::command]
pub fn request_shared_frame_buffer(app: AppHandle) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let window = app
            .get_webview_window("main")
            .ok_or("Main window not found")?;
        let size = window.outer_size().map_err(|e| e.to_string())?;
        let scale = window.scale_factor().unwrap_or(1.0);
        let pad_phys = (40.0 * scale).round() as u32;
        crate::shared_frame::page_ready(
            &window,
            size.width + 2 * pad_phys,
            size.height + 2 * pad_phys,
        );
    }
    #[cfg(not(target_os = "windows"))]
    let _ = app;
    Ok(())
}

/// Which renderer draws the glass: "native" (a composition layer under the
/// webview, see native_glass.rs) or "webgl" (captured frames drawn in the
/// page).
#[tauri::command]
pub fn glass_backend() -> &'static str {
    #[cfg(target_os = "windows")]
    if crate::native_glass::is_ready() {
        return "native";
    }
    "webgl"
}

/// Live glass parameters from the settings UI for the native renderer.
#[cfg(target_os = "windows")]
#[tauri::command]
pub fn set_native_glass_params(params: crate::native_glass::GlassParams) {
    crate::native_glass::set_params(params);
}

#[cfg(not(target_os = "windows"))]
#[tauri::command]
pub fn set_native_glass_params(params: serde_json::Value) {
    let _ = params;
}

#[tauri::command]
pub async fn set_capture_fps(app: AppHandle, fps: u32) -> Result<(), String> {
    let fps_clamped = fps.clamp(15, 60);
    crate::capture::CAPTURE_FPS.store(fps_clamped, std::sync::atomic::Ordering::Relaxed);
    if crate::capture::is_active() {
        restart_capture_for_window(&app).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn a_drive_that_windows_cannot_name_is_used_as_written() {
        let error = || std::io::Error::from_raw_os_error(1);
        let dir = TestDir::new("written");
        let file = dir.0.join("记录.txt");
        std::fs::write(&file, b"x").unwrap();
        assert_eq!(path_as_written(&file, error()).unwrap(), file);
        let folder = path_as_written(&dir.0.join(""), error()).unwrap();
        assert_eq!(folder.as_os_str(), dir.0.as_os_str());
        // What is not there stays an error, the first one.
        for other in ["gone.txt", "../记录.txt", "记录.txt."] {
            let other = path_as_written(&dir.0.join(other), error()).unwrap_err();
            assert_eq!(other.raw_os_error(), Some(1));
        }
        assert!(real_path(&dir.0.join("gone.txt")).is_err());
        assert_eq!(real_path(&file).unwrap(), file.canonicalize().unwrap());
    }

    #[test]
    fn test_is_safe_path_allows_normal() {
        assert!(is_safe_path(Path::new(r"C:\Users\me\file.txt")));
        assert!(is_safe_path(Path::new(r"D:\folder")));
        assert!(is_safe_path(Path::new(r"\\?\C:\very\long\path")));
    }

    #[test]
    fn test_is_safe_path_rejects_unc_share() {
        assert!(!is_safe_path(Path::new(r"\\server\share")));
        assert!(!is_safe_path(Path::new(r"\\?\UNC\server\share")));
        assert!(!is_safe_path(Path::new(r"\\?\unc\server\share")));
        // Forward-slash UNC must be rejected too (normalized internally).
        assert!(!is_safe_path(Path::new(r"//server/share")));
    }

    #[test]
    fn test_is_safe_path_rejects_device_namespace() {
        assert!(!is_safe_path(Path::new(r"\\.\PhysicalDrive0")));
        assert!(!is_safe_path(Path::new(r"\\.\PIPE\foo")));
        assert!(!is_safe_path(Path::new(
            r"\\?\GLOBALROOT\Device\HarddiskVolumeShadowCopy1"
        )));
        assert!(!is_safe_path(Path::new(r"\\?\Volume{abc}\file.txt")));
    }

    #[test]
    fn variables_in_a_path_are_filled_in() {
        let (name, value) = std::env::vars()
            .find(|(k, _)| k == "PATH" || k == "Path")
            .unwrap();
        assert_eq!(expand_variables(format!("%{name}%\\a")), value + "\\a");
        assert_eq!(expand_variables("%NoSuch%\\100%".into()), "%NoSuch%\\100%");
    }

    /// Registers `new` with `status` while other programs hold `taken`.
    fn switch(status: &ShortcutStatus, new: &str, taken: &[&str]) -> (ShortcutStatus, bool) {
        let (status, result) = status.switch_to(new, |s| {
            (!taken.contains(&s)).then_some(()).ok_or("taken".into())
        });
        (status, result.is_ok())
    }

    fn shortcut(wanted: &str, active: Option<&str>) -> ShortcutStatus {
        ShortcutStatus {
            wanted: wanted.into(),
            active: active.map(Into::into),
        }
    }

    #[test]
    fn a_taken_shortcut_stays_the_choice_and_the_fallback_works_meanwhile() {
        let start = shortcut("Alt+Space", None);
        let (status, ok) = switch(&start, "Alt+Space", &["Alt+Space"]);
        assert_eq!(status, shortcut("Alt+Space", Some(FALLBACK_SHORTCUT)));
        assert!(ok);
        assert_eq!(
            status.tray_tooltip(),
            "FromZero Launcher — Alt+Space 被占用，用 Ctrl+Shift+Space 呼出"
        );
        // The Windows key goes by the name on the keyboard.
        assert_eq!(
            shortcut("Super+Alt+Z", None).tray_tooltip(),
            "FromZero Launcher — Win+Alt+Z 被占用，单击呼出"
        );
        // Saving other settings neither fails nor drops the fallback, and
        // takes the shortcut back once it is free.
        assert_eq!(
            switch(&status, "Alt+Space", &["Alt+Space"]),
            (status.clone(), true)
        );
        let free = shortcut("Alt+Space", Some("Alt+Space"));
        assert_eq!(switch(&status, "Alt+Space", &[]), (free, true));
        // Nothing is free.
        let none = shortcut("Alt+Space", None);
        assert_eq!(
            switch(&start, "Alt+Space", &["Alt+Space", FALLBACK_SHORTCUT]),
            (none, true)
        );
    }

    /// The names keyName in settings-ui.js makes.
    #[test]
    fn recorded_key_names_can_be_registered() {
        use std::str::FromStr;
        for key in [
            "2",
            "A",
            "`",
            "-",
            "=",
            "[",
            "]",
            "\\",
            ";",
            "'",
            ",",
            ".",
            "/",
            "Up",
            "Down",
            "Left",
            "Right",
            "Space",
            "Tab",
            "Enter",
            "Backspace",
            "Insert",
            "Delete",
            "Home",
            "End",
            "PageUp",
            "PageDown",
            "Pause",
            "PrintScreen",
            "ScrollLock",
            "F24",
            "Num7",
            "NumAdd",
            "NumSubtract",
            "NumMultiply",
            "NumDivide",
            "NumDecimal",
            "NumEnter",
        ] {
            let shortcut = format!("Ctrl+Alt+Shift+Super+{key}");
            let parsed = tauri_plugin_global_shortcut::Shortcut::from_str(&shortcut);
            assert!(parsed.is_ok(), "{key}");
        }
    }

    #[test]
    fn a_newly_picked_shortcut_that_is_taken_leaves_the_old_one_working() {
        let old = shortcut("Alt+Space", Some("Alt+Space"));
        assert_eq!(switch(&old, "Ctrl+Q", &["Ctrl+Q"]), (old.clone(), false));
        let picked = shortcut("Ctrl+Q", Some("Ctrl+Q"));
        assert_eq!(switch(&old, "Ctrl+Q", &[]), (picked, true));
        // Also when the old one is taken and the fallback stands in for it.
        let taken = shortcut("Alt+Space", Some(FALLBACK_SHORTCUT));
        assert_eq!(
            switch(&taken, "Ctrl+Q", &["Ctrl+Q", "Alt+Space"]),
            (taken.clone(), false)
        );
        let fallback = shortcut(FALLBACK_SHORTCUT, Some(FALLBACK_SHORTCUT));
        assert_eq!(switch(&taken, FALLBACK_SHORTCUT, &[]), (fallback, true));
    }

    #[test]
    fn window_is_centred_on_any_screen() {
        assert_eq!(centered((0, 0, 1920, 1080), (640, 450)), (640, 315));
        // Left of the primary screen, at 150 %.
        assert_eq!(
            centered((-2560, -200, 2560, 1440), (960, 675)),
            (-1760, 182)
        );
        assert_eq!(centered((0, 0, 600, 400), (640, 450)), (-20, -25));
    }

    #[test]
    fn installers_ask_first_scripts_stay_closed_documents_open() {
        for ext in ["exe", "msi", "lnk", "bat"] {
            assert_eq!(open_rule(ext), OpenRule::Confirm, "{ext}");
        }
        for ext in ["vbs", "js", "scr", "hta", "ps1", "reg"] {
            assert_eq!(open_rule(ext), OpenRule::Refuse, "{ext}");
        }
        for ext in ["pdf", "docx", "zip", ""] {
            assert_eq!(open_rule(ext), OpenRule::Open, "{ext}");
        }
    }

    #[test]
    fn a_confirmation_counts_once_and_only_for_the_file_asked_about() {
        let program = |path: &str, size| Program {
            path: path.into(),
            size,
            modified: None,
        };
        let mut pending = None;
        // Confirming what was never asked about only asks.
        assert!(!confirm_program(&mut pending, program("a.exe", 1), true));
        assert!(!confirm_program(&mut pending, program("b.exe", 1), true));
        // Another file took its place in the meantime.
        assert!(!confirm_program(&mut pending, program("b.exe", 2), true));
        assert!(!confirm_program(&mut pending, program("b.exe", 2), false));
        assert!(confirm_program(&mut pending, program("b.exe", 2), true));
        assert!(!confirm_program(&mut pending, program("b.exe", 2), true));
    }

    #[test]
    fn limited_search_matches_full_stable_ranking() {
        let apps: Vec<_> = [
            "wxz",
            "MyWX",
            "微信",
            "wx",
            "Wx",
            "WXa",
            "微信助手",
            "Chrome",
            "微信",
            "wxB",
            "微笑",
        ]
        .iter()
        .enumerate()
        .map(|(i, &name)| AppItem {
            name: name.into(),
            program: String::new(),
            path: i.to_string(),
            target: String::new(),
            icon_path: String::new(),
        })
        .collect();
        let index = AppIndex::new(&apps);
        for query in [" WX ", "微", "weix", "ixin", "chr", "not-found", ""] {
            let q = Query::new(query);
            let mut expected: Vec<_> = apps
                .iter()
                .filter_map(|app| {
                    let name = app.name.to_lowercase();
                    let keys = AppKeys::new(&app.name, &app.program);
                    let score = keys.score(&q);
                    let key = (Reverse(score), !keys.is_typed_out(&q), name);
                    (q.is_empty() || score > 0).then_some((key, &app.path))
                })
                .collect();
            if !q.is_empty() {
                expected.sort_by(|a, b| a.0.cmp(&b.0));
            }
            for limit in [Some(0), Some(1), Some(7), Some(100), None] {
                let actual = index.search(query, limit, |_| (0, 0));
                assert_eq!(
                    actual.iter().map(|app| &app.path).collect::<Vec<_>>(),
                    expected
                        .iter()
                        .take(limit.unwrap_or(usize::MAX))
                        .map(|item| item.1)
                        .collect::<Vec<_>>(),
                    "query={query:?}, limit={limit:?}"
                );
            }
        }
    }

    #[test]
    fn of_equal_matches_the_name_that_was_typed_out_comes_first() {
        let app = |name: &str| AppItem {
            name: name.to_string(),
            program: String::new(),
            path: name.to_string(),
            target: String::new(),
            icon_path: String::new(),
        };
        let index = AppIndex::new(
            &[
                "AMD Software: Adrenalin Edition",
                "Android Studio",
                "OBS Studio",
                "Obsidian",
                "万兴喵影",
                "仙剑奇侠传七",
                "印象笔记",
                "微信",
                "相机",
                "角色扮演",
                "记事本",
                "运行",
            ]
            .map(app),
        );
        for (query, name) in [
            ("as", "Android Studio"),
            ("obs", "OBS Studio"),
            ("wx", "微信"),
            ("xj", "相机"),
            ("jsb", "记事本"),
            ("yx", "运行"),
        ] {
            assert_eq!(
                index.search(query, Some(1), |_| (0, 0))[0].name,
                name,
                "{query}"
            );
        }
        // One launch of the other app counts for more.
        let used = |path: &str| (if path == "印象笔记" { 6 } else { 0 }, 0);
        assert_eq!(index.search("yx", Some(1), used)[0].name, "印象笔记");
    }

    #[test]
    fn apps_in_use_move_up_but_never_past_the_exact_name() {
        let apps: Vec<_> = ["Calculator", "Google Chrome", "C", "Discord"]
            .iter()
            .map(|name| AppItem {
                name: name.to_string(),
                program: String::new(),
                path: name.to_string(),
                target: String::new(),
                icon_path: String::new(),
            })
            .collect();
        let index = AppIndex::new(&apps);
        let mut usage = Usage::default();
        let search = |usage: &Usage| -> Vec<String> {
            let found = index.search("c", None, |path| usage.rank(path, 0));
            found.into_iter().map(|app| app.name).collect()
        };
        assert_eq!(
            search(&usage),
            ["C", "Calculator", "Google Chrome", "Discord"]
        );
        for _ in 0..3 {
            usage.record("Google Chrome", 0);
        }
        assert_eq!(
            search(&usage),
            ["C", "Google Chrome", "Calculator", "Discord"]
        );
        for _ in 0..100 {
            usage.record("Google Chrome", 0);
            usage.record("Discord", 0);
        }
        // "Discord" only has a c inside a word.
        assert_eq!(
            search(&usage),
            ["C", "Google Chrome", "Calculator", "Discord"]
        );
    }

    /// Two months of use, then one letter.
    #[test]
    fn of_the_usual_apps_the_one_opened_most_comes_first() {
        let first = |query: &str, launches_per_week: &[(&str, u64)]| {
            const HOUR: u64 = 60 * 60;
            let apps: Vec<_> = launches_per_week
                .iter()
                .map(|(name, _)| AppItem {
                    name: name.to_string(),
                    program: String::new(),
                    path: name.to_string(),
                    target: String::new(),
                    icon_path: String::new(),
                })
                .collect();
            let mut usage = Usage::default();
            for hour in 0..60 * 24 {
                for &(name, times) in launches_per_week {
                    if times > 0 && hour % (7 * 24 / times) == 0 {
                        usage.record(name, hour * HOUR);
                    }
                }
            }
            let now = 60 * 24 * HOUR;
            let found = AppIndex::new(&apps).search(query, Some(1), |path| usage.rank(path, now));
            found[0].name.clone()
        };
        assert_eq!(first("c", &[("Clash Verge", 2), ("Cursor", 56)]), "Cursor");
        assert_eq!(
            first("c", &[("Clash Verge", 56), ("Cursor", 2)]),
            "Clash Verge"
        );
        // A name in letters is no better a match for one letter than 微信.
        assert_eq!(first("w", &[("WPS Office", 2), ("微信", 56)]), "微信");
        assert_eq!(first("w", &[("WPS Office", 0), ("微信", 1)]), "微信");
        assert_eq!(first("w", &[("WPS Office", 2), ("微信", 1)]), "WPS Office");
        assert_eq!(first("w", &[("微信", 0), ("WPS Office", 0)]), "WPS Office");
    }

    struct TestDir(std::path::PathBuf);

    impl TestDir {
        fn new(label: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "fromzero-{label}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn directory_page_keeps_the_first_names_counts_the_rest_and_filters_parent() {
        let dir = TestDir::new("page");
        let path = dir.0.to_str().unwrap();
        for i in (0..230).rev() {
            std::fs::write(dir.0.join(format!("Doc{i:03}.TXT")), b"x").unwrap();
        }
        std::fs::create_dir(dir.0.join("zDoc")).unwrap();
        std::fs::create_dir(dir.0.join("node_modules")).unwrap();
        let token = SearchToken::new(&Arc::default());
        let Listing { files: page, more } = list_directory_sync(path, "", &token).unwrap();
        assert_eq!((page.len(), more), (201, 32));
        assert_eq!(page[0].name, "..");
        // Search skips it, but it is there.
        assert_eq!(page[1].name, "node_modules");
        assert_eq!(page[2].name, "zDoc");
        assert_eq!(page[200].name, "Doc197.TXT");
        let Listing {
            files: filtered,
            more,
        } = list_directory_sync(path, "DOC", &token).unwrap();
        assert_eq!((filtered.len(), more), (200, 31));
        // What starts with the typed text comes before a folder that only
        // contains it.
        assert_eq!(filtered[0].name, "Doc000.TXT");
        assert_eq!(filtered[199].name, "Doc199.TXT");
        assert_eq!(filtered[199].extension, "txt");
        let exact = list_directory_sync(path, "doc228.txt", &token).unwrap();
        assert_eq!((exact.files.len(), exact.more), (1, 0));
        assert_eq!(exact.files[0].name, "Doc228.TXT");
        std::fs::create_dir(dir.0.join(".hidden")).unwrap();
        #[cfg(target_os = "windows")]
        std::process::Command::new("attrib")
            .arg("+h")
            .arg(dir.0.join(".hidden"))
            .status()
            .unwrap();
        let names = |term: &str| -> Vec<String> {
            let items = list_directory_sync(path, term, &token).unwrap().files;
            items.into_iter().map(|item| item.name).collect()
        };
        assert!(!names("").contains(&".hidden".to_string()));
        assert!(names("hidden").is_empty());
        assert_eq!(names(".HID"), [".hidden"]);
        assert!(list_directory_sync(path, "missing", &token)
            .unwrap()
            .files
            .is_empty());
    }

    #[test]
    fn a_folder_is_listed_in_the_order_of_explorer() {
        let dir = TestDir::new("order");
        for i in 1..=210 {
            std::fs::write(dir.0.join(format!("第{i}章.txt")), b"x").unwrap();
        }
        for name in ["Part 10", "part 9"] {
            std::fs::create_dir(dir.0.join(name)).unwrap();
        }
        std::fs::write(dir.0.join("my 第2章.txt"), b"x").unwrap();
        let token = SearchToken::new(&Arc::default());
        let names = |term: &str| -> Vec<String> {
            let listing = list_directory_sync(dir.0.to_str().unwrap(), term, &token).unwrap();
            listing.files.into_iter().map(|item| item.name).collect()
        };
        let chapters = |from, to| (from..=to).map(|i| format!("第{i}章.txt"));
        let all = names("");
        assert_eq!(all[..4], ["..", "part 9", "Part 10", "my 第2章.txt"]);
        // The page holds the first ones of all, not just of those read first.
        assert!(all[4..].iter().cloned().eq(chapters(1, 197)));
        assert!(names("第").into_iter().eq(chapters(1, 200)));
        assert_eq!(names("第2章"), ["第2章.txt", "my 第2章.txt"]);
    }

    #[test]
    fn cancelled_search_stops_without_invalidating_next_request() {
        let dir = TestDir::new("cancel");
        let epoch = Arc::default();
        let old = SearchToken::new(&epoch);
        epoch.fetch_add(1, Ordering::Relaxed);
        let current = SearchToken::new(&epoch);
        std::fs::write(dir.0.join("当前.TXT"), b"a").unwrap();
        assert!(list_directory_sync(dir.0.to_str().unwrap(), "", &old)
            .unwrap()
            .files
            .is_empty());
        let listed = list_directory_sync(dir.0.to_str().unwrap(), "当前", &current).unwrap();
        assert_eq!(listed.files[0].name, "当前.TXT");
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn listings_show_junctions_but_recursion_skips_them() {
        let dir = TestDir::new("junction");
        let target = dir.0.join("real");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("Match.txt"), b"x").unwrap();
        std::fs::write(dir.0.join("a.txt"), b"x").unwrap();
        // Junctions need no privileges, unlike symbolic links.
        let created = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(dir.0.join("link"))
            .arg(&target)
            .output()
            .unwrap();
        assert!(created.status.success(), "{created:?}");
        let token = SearchToken::new(&Arc::default());
        let listed = list_directory_sync(dir.0.to_str().unwrap(), "link", &token)
            .unwrap()
            .files;
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "link");
        // A folder like any other, before the files.
        assert!(listed[0].is_dir);
        let listed = list_directory_sync(dir.0.to_str().unwrap(), "", &token).unwrap();
        let names: Vec<_> = listed.files.iter().map(|item| &*item.name).collect();
        assert_eq!(names, ["..", "link", "real", "a.txt"]);
        let inside = list_directory_sync(&listed.files[1].path, "match", &token).unwrap();
        assert_eq!(inside.files[0].name, "Match.txt");
        let preview =
            crate::preview::build_preview(&dir.0, &|entry| visible_entry(entry).is_none()).unwrap();
        assert!(preview.content.lines().any(|line| line == "📁 link"));
        let walk = Walk::start(vec![dir.0.clone()], Duration::from_secs(10));
        let (found, _) = walk.search("match", 9, Some(Stage::Near), || false);
        assert_eq!(found.len(), 1);
        assert!(found[0].path.ends_with("real/Match.txt"));
    }
}
