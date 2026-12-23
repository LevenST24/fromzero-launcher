use crate::indexer::{self, AppItem};
use crate::matching::{AppKeys, Query};
use crate::settings::{self, Settings};
use crate::usage::{self, Usage};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap};
use std::sync::atomic::{AtomicU64, Ordering};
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
                .map(|app| AppKeys::new(&app.name, &app.program))
                .collect(),
        }
    }

    /// `bonus` ranks an app that is often used above a slightly better match.
    fn search(
        &self,
        query: &str,
        limit: Option<usize>,
        bonus: impl Fn(&str) -> u32,
    ) -> Vec<AppItem> {
        let limit = limit.unwrap_or(self.items.len()).min(self.items.len());
        let query = Query::new(query);
        if query.is_empty() || limit == 0 {
            return self.items[..limit].to_vec();
        }

        // Keep only the best visible rows. The original position breaks ties
        // between shortcuts with identical display names, as in a stable sort.
        let mut best = BinaryHeap::new();
        for (i, (app, keys)) in self.items.iter().zip(&self.keys).enumerate() {
            let score = keys.score(&query);
            if score == 0 {
                continue;
            }
            let key = (Reverse(score + bonus(&app.path)), keys.name.as_str(), i);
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
            .map(|(_, _, i)| self.items[i].clone())
            .collect()
    }
}

pub struct AppState {
    pub apps: Mutex<AppIndex>,
    pub usage: Mutex<Usage>,
    pub refresh_lock: Mutex<()>,
    pub scanned: Mutex<Option<LastScan>>,
    pub search_epoch: Arc<AtomicU64>,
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

/// (Re)start the background capture for the main window using its current
/// geometry. `capture::start` is idempotent, so this doubles as a restart.
async fn restart_capture_for_window(app_handle: &AppHandle) -> Result<(), String> {
    let window = app_handle
        .get_webview_window("main")
        .ok_or("Main window not found")?;
    let pos = window.outer_position().map_err(|e| e.to_string())?;
    let size = window.outer_size().map_err(|e| e.to_string())?;
    let scale = window.scale_factor().unwrap_or(1.0);
    let pad_phys = (40.0 * scale).round() as u32; // 40 CSS px padding
    #[cfg(target_os = "windows")]
    crate::shared_frame::ensure_for_window(
        &window,
        size.width + 2 * pad_phys,
        size.height + 2 * pad_phys,
    );
    let window_for_capture = window.clone();
    let capture_epoch = crate::capture::lifecycle_epoch();
    tokio::task::spawn_blocking(move || {
        if !window_for_capture.is_visible().unwrap_or(false)
            || !window_for_capture.is_focused().unwrap_or(false)
        {
            return Err("安全限制: 窗口不可见时无法启动后台捕获。".to_string());
        }
        crate::capture::start_for_epoch(
            capture_epoch,
            pos.x,
            pos.y,
            size.width,
            size.height,
            pad_phys,
        )
        .map(|_| ())
    })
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
) -> Result<(), String> {
    let _guard = state.settings_lock.lock().map_err(|e| e.to_string())?;

    // Use caller-provided old settings to avoid a synchronous disk read under lock
    let old_settings = old_settings.unwrap_or_else(|| settings::load_settings(&app_handle));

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

    settings::save_settings(&app_handle, &settings)?;

    if old_settings.custom_app_dirs != settings.custom_app_dirs {
        refresh_apps(app_handle, None, false, true);
    }

    Ok(())
}

#[tauri::command]
pub fn bump_recent_app(
    app_handle: AppHandle,
    state: State<'_, AppState>,
    path: String,
) -> Result<Settings, String> {
    {
        let mut usage = state.usage.lock().unwrap_or_else(|e| e.into_inner());
        usage.record(&path, usage::now());
        if let Err(e) = usage.save(&app_handle) {
            eprintln!("[FromZero] Failed to save app usage: {e}");
        }
    }

    let _guard = state.settings_lock.lock().map_err(|e| e.to_string())?;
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

/// On first run reuse the Start Menu already returned to the UI. A warm cache
/// or a settings change needs a fresh Start Menu scan as well. `quiet` is for
/// a refresh nobody waits for: it yields to everything else on the computer.
/// Without `libraries`, the portable programs on the other drives are kept as
/// they were.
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
        if libraries {
            indexer::scan_libraries(&app, &mut apps);
        } else {
            let index = state.apps.lock().unwrap_or_else(|e| e.into_inner());
            let previous = Arc::clone(&index.items);
            drop(index);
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
            let _ = app.emit("apps-updated", &apps);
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
                // Portable apps remain discoverable if PowerShell is unavailable.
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
        Ok(index) => index.search(&query, limit, |path| usage.bonus(path, now)),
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
    if !indexer::is_packaged(&path) && !path_buf.exists() {
        return Err(format!("应用文件路径不存在: {}", path));
    }

    // Security verification: Whitelist execution to only allow files in scanned apps cache
    let is_whitelisted = if let Ok(apps) = state.apps.lock() {
        apps.items.iter().any(|app| app.path == path)
    } else {
        false
    };

    if !is_whitelisted {
        return Err("Security Error: Target application is not in the whitelist".to_string());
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
        if let Some(folder) = folder {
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
        shell_open(&path, folder).map_err(|e| format!("Failed to launch app: {}", e))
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
        return Err("安全限制: 不允许访问网络或共享(UNC)路径。".to_string());
    }
    tokio::task::spawn_blocking(move || {
        let path_buf = path_buf
            .canonicalize()
            .map_err(|e| format!("路径解析失败: {}", e))?;
        if !is_safe_path(&path_buf) {
            return Err("安全限制: 路径解析后指向网络、共享或设备路径。".to_string());
        }

        // Security restriction: Force path to be a directory, preventing EXE execution
        if !path_buf.is_dir() {
            return Err("Security Error: The path is not a folder directory".to_string());
        }

        let folder = clean_path_str(path_buf.to_string_lossy().into_owned());
        shell_open(&folder, None).map_err(|e| format!("Failed to open folder: {}", e))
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
        .map_err(|e| format!("Failed to open search: {}", e))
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
            // Not through rundll32: it calls every function with a window
            // handle first, which this one takes for "hibernate". In a thread,
            // as it returns when the computer wakes up.
            #[cfg(target_os = "windows")]
            std::thread::spawn(|| unsafe {
                if !windows::Win32::System::Power::SetSuspendState(false, false, false) {
                    let error = windows::core::Error::from_win32();
                    eprintln!("[FromZero] ✗ Failed to put the computer to sleep: {error}");
                }
            });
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

/// Move the hidden window to the screen the mouse is on. On the same screen it
/// stays where it is.
#[cfg(target_os = "windows")]
fn follow_mouse(window: &tauri::WebviewWindow) {
    // The WebGL glass captures the primary screen only, where the window
    // opens.
    if window.is_visible().unwrap_or(true) || !crate::native_glass::is_ready() {
        return;
    }
    let screens = || -> tauri::Result<_> {
        let mouse = window.cursor_position()?;
        let to = window.monitor_from_point(mouse.x, mouse.y)?;
        Ok((window.current_monitor()?, to, window.outer_size()?))
    };
    let Ok((from, Some(to), size)) = screens() else {
        return;
    };
    let scale = match &from {
        Some(from) if from.position() == to.position() => return,
        Some(from) => to.scale_factor() / from.scale_factor(),
        None => 1.0,
    };
    let size = size.to_logical::<f64>(1.0).to_physical::<u32>(scale);
    let screen = (
        to.position().x,
        to.position().y,
        to.size().width,
        to.size().height,
    );
    let (x, y) = centered(screen, (size.width, size.height));
    let _ = window.set_position(tauri::PhysicalPosition::new(x, y));
}

/// Show the main window and force it to the foreground. `set_focus` alone is
/// often ignored by Windows' foreground-lock policy when the request comes
/// from a background process (tray click, single-instance signal, hotkey).
pub fn show_and_focus_window(window: &tauri::WebviewWindow) {
    #[cfg(target_os = "windows")]
    {
        crate::idle::wake(window);
        follow_mouse(window);
    }
    let _ = window.show();
    let _ = window.set_focus();
    refresh_on_summon(window.app_handle());
    #[cfg(target_os = "windows")]
    {
        use std::ffi::c_void;
        type SetForegroundWindowFn = unsafe extern "system" fn(hwnd: *mut c_void) -> i32;
        // Resolve SetForegroundWindow once; user32.dll stays loaded for the
        // process lifetime so the raw fn pointer remains valid.
        static SET_FG: std::sync::OnceLock<Option<SetForegroundWindowFn>> =
            std::sync::OnceLock::new();
        let set_fg = SET_FG.get_or_init(|| unsafe {
            let user32_name = std::ffi::CString::new("user32.dll").ok()?;
            let user32 = winapi::um::libloaderapi::LoadLibraryA(user32_name.as_ptr());
            if user32.is_null() {
                return None;
            }
            let func_name = std::ffi::CString::new("SetForegroundWindow").ok()?;
            let proc_addr = winapi::um::libloaderapi::GetProcAddress(user32, func_name.as_ptr());
            if proc_addr.is_null() {
                None
            } else {
                Some(std::mem::transmute::<
                    *mut winapi::shared::minwindef::__some_function,
                    SetForegroundWindowFn,
                >(proc_addr))
            }
        });
        if let (Ok(hwnd), Some(set_fg)) = (window.hwnd(), set_fg) {
            unsafe {
                set_fg(hwnd.0);
            }
        }
    }

    // Pre-warm the background capture in parallel with the window fade-in and
    // webview focus event: WGC session creation costs hundreds of ms, and the
    // frontend's own start_bg_capture will hit the already-live session.
    if let (Ok(pos), Ok(size)) = (window.outer_position(), window.outer_size()) {
        let scale = window.scale_factor().unwrap_or(1.0);
        let pad_phys = (40.0 * scale).round() as u32;
        #[cfg(target_os = "windows")]
        crate::shared_frame::ensure_for_window(
            window,
            size.width + 2 * pad_phys,
            size.height + 2 * pad_phys,
        );
        let window_for_capture = window.clone();
        let capture_epoch = crate::capture::lifecycle_epoch();
        std::thread::spawn(move || {
            if !window_for_capture.is_visible().unwrap_or(false)
                || !window_for_capture.is_focused().unwrap_or(false)
            {
                return;
            }
            if let Err(e) = crate::capture::start_for_epoch(
                capture_epoch,
                pos.x,
                pos.y,
                size.width,
                size.height,
                pad_phys,
            ) {
                eprintln!("[FromZero] Capture pre-warm failed: {}", e);
            }
        });
    }
}

fn toggle_window_visibility(window: &tauri::WebviewWindow) {
    let is_visible = window.is_visible().unwrap_or(false);
    let is_focused = window.is_focused().unwrap_or(false);
    if is_visible && is_focused {
        let _ = window.hide();
    } else {
        show_and_focus_window(window);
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

impl ShortcutStatus {
    /// What to do about a hotkey that does not work, for the tray icon.
    pub fn tray_tooltip(&self) -> String {
        let hint = match &self.active {
            Some(active) if *active == self.wanted => "双击呼出，右键菜单".to_string(),
            Some(active) => format!("{} 被占用，用 {active} 呼出", self.wanted),
            None => format!("{} 被占用，双击呼出", self.wanted),
        };
        format!("FromZero Launcher — {hint}")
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
/// fallback works instead; the setting stays, so the next start tries again.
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
    let (new, result) = status.switch_to(shortcut, |s| register_shortcut_internal(app, s));
    if new != *status {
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
    result
}

fn register_shortcut_internal(app_handle: &AppHandle, shortcut_str: &str) -> Result<(), String> {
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
    let _ = app_handle.global_shortcut().unregister_all();
    // Defensively unregister the target shortcut specifically: unregister_all()
    // does not always evict an identical combo from the underlying manager, which
    // otherwise surfaces as "HotKey already registered" when re-binding the same
    // key (e.g. switching back to a previously-used shortcut). Ignore the error
    // raised when it simply wasn't registered.
    let _ = app_handle.global_shortcut().unregister(shortcut);

    match app_handle
        .global_shortcut()
        .on_shortcut(shortcut, move |app, _shortcut, event| {
            if let tauri_plugin_global_shortcut::ShortcutState::Pressed = event.state {
                if let Some(window) = app.get_webview_window("main") {
                    toggle_window_visibility(&window);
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
            Err(format!("快捷键 '{}' 注册失败: {}", shortcut_str, e))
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

fn clean_path_str(path: String) -> String {
    if let Some(stripped) = path.strip_prefix(r"\\?\") {
        stripped.to_string()
    } else {
        path
    }
}

/// Read each entry once, before building paths or formatting result metadata.
/// None for what Explorer does not show either.
fn visible_entry(entry: &std::fs::DirEntry) -> Option<(String, std::fs::Metadata)> {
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
fn is_link(metadata: &std::fs::Metadata) -> bool {
    metadata.file_type().is_symlink()
}

fn file_item_from_meta(
    name: String,
    path: std::path::PathBuf,
    metadata: &std::fs::Metadata,
) -> FileItem {
    let is_dir = metadata.is_dir();
    let size = if is_dir { 0 } else { metadata.len() };
    let extension = if is_dir {
        String::new()
    } else {
        path.extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    };
    let modified = metadata
        .modified()
        .ok()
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
const IGNORED_DIRS: &[&str] = &[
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

#[tauri::command]
pub async fn list_directory(
    path: String,
    search_term: String,
    state: State<'_, AppState>,
) -> Result<Vec<FileItem>, String> {
    let token = SearchToken::new(&state.search_epoch);
    tokio::task::spawn_blocking(move || list_directory_sync(&path, &search_term, &token))
        .await
        .map_err(|e| format!("Directory listing thread failed: {}", e))?
}

fn list_directory_sync(
    path: &str,
    search_term: &str,
    token: &SearchToken,
) -> Result<Vec<FileItem>, String> {
    if token.cancelled() {
        return Ok(Vec::new());
    }
    let dir_path = std::path::PathBuf::from(path);
    if !is_safe_path(&dir_path) {
        return Err("安全限制: 不允许访问网络或共享(UNC)路径。".to_string());
    }
    // Canonicalize to resolve .. and symlinks for security
    let dir_path = dir_path
        .canonicalize()
        .map_err(|e| format!("路径解析失败: {}", e))?;
    if !is_safe_path(&dir_path) {
        return Err("安全限制: 路径解析后指向网络、共享或设备路径。".to_string());
    }
    if !dir_path.is_dir() {
        return Err(format!("不是目录: {}", path));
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
    let entries =
        std::fs::read_dir(&dir_path).map_err(|e| format!("无法读取目录 {}: {}", path, e))?;
    let search_lower = search_term.to_lowercase();
    // Keep only the first page, even in directories with thousands of entries.
    // Position is the stable tie-breaker for names differing only in case.
    let limit = 50 - items.len();
    let mut page = BTreeMap::new();
    for (position, entry) in entries.flatten().enumerate() {
        if token.cancelled() {
            return Ok(Vec::new());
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
        let key = (rank, !metadata.is_dir(), lower, position);
        if page.len() == limit {
            if page.last_key_value().is_some_and(|(last, _)| key >= *last) {
                continue;
            }
            page.pop_last();
        }
        page.insert(key, file_item_from_meta(name, entry.path(), &metadata));
    }
    items.extend(page.into_values());
    Ok(items)
}

#[tauri::command]
pub async fn search_files(
    app: AppHandle,
    query: String,
    is_inline: Option<bool>,
    state: State<'_, AppState>,
) -> Result<Vec<FileItem>, String> {
    let is_inline = is_inline.unwrap_or(false);
    let token = SearchToken::new(&state.search_epoch);
    tokio::task::spawn_blocking(move || {
        let query_lower = query.trim().to_lowercase();
        if query_lower.is_empty() || token.cancelled() {
            return Ok(Vec::new());
        }

        let mut search_roots = user_folders(&app);
        if !is_inline {
            let drives = indexer::secondary_drives(true);
            search_roots.extend(drives.into_iter().map(Into::into));
        }

        let mut found = FoundFiles::default();
        for root in &search_roots {
            if token.cancelled() {
                return Ok(Vec::new());
            }
            search_recursive(root, &query_lower, &mut found, 3, &token);
        }
        Ok(found.best(&query_lower))
    })
    .await
    .map_err(|e| format!("Search thread failed: {}", e))?
}

/// Desktop, Documents, Downloads and Pictures, where Windows has them now:
/// OneDrive's backup and the user can move them.
fn user_folders(app: &AppHandle) -> Vec<std::path::PathBuf> {
    let paths = app.path();
    [
        paths.desktop_dir(),
        paths.document_dir(),
        paths.download_dir(),
        paths.picture_dir(),
    ]
    .into_iter()
    .flatten()
    .filter(|folder| is_safe_path(folder))
    .collect()
}

const MAX_FILE_RESULTS: usize = 30;

/// What a search has come across. It goes on past a full page, because the
/// folder read last may hold the best match, but not for long.
#[derive(Default)]
struct FoundFiles {
    items: Vec<FileItem>,
    page_full: Option<Instant>,
}

impl FoundFiles {
    fn push(&mut self, item: FileItem) {
        self.items.push(item);
        if self.items.len() == MAX_FILE_RESULTS {
            self.page_full = Some(Instant::now());
        }
    }

    fn enough(&self) -> bool {
        const MOST: usize = 500;
        const EXTRA_TIME: Duration = Duration::from_millis(300);
        self.items.len() >= MOST || self.page_full.is_some_and(|at| at.elapsed() > EXTRA_TIME)
    }

    /// The page to show: the exact name, then names that start with the
    /// query, then those with a word that does, then the rest.
    fn best(self, query: &str) -> Vec<FileItem> {
        let rank = |item: &FileItem| {
            let name = item.name.to_lowercase();
            let stem = name.strip_suffix(&format!(".{}", item.extension));
            let rank = if name == query || stem == Some(query) {
                0
            } else if name.starts_with(query) {
                1
            } else if name.match_indices(query).any(|(at, _)| {
                let before = name[..at].chars().next_back();
                before.is_some_and(|c| !c.is_ascii_alphanumeric())
            }) {
                2
            } else {
                3
            };
            (rank, !item.is_dir, name)
        };
        let mut items = self.items;
        items.sort_by_cached_key(rank);
        items.truncate(MAX_FILE_RESULTS);
        items
    }
}

fn search_recursive(
    dir: &std::path::Path,
    query: &str,
    found: &mut FoundFiles,
    depth_left: usize,
    token: &SearchToken,
) {
    if token.cancelled() || found.enough() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if token.cancelled() || found.enough() {
            return;
        }
        let Some((name, metadata)) = visible_entry(&entry) else {
            continue;
        };
        if is_link(&metadata) || IGNORED_DIRS.iter().any(|d| d.eq_ignore_ascii_case(&name)) {
            continue;
        }
        let matched = name.to_lowercase().contains(query);
        if metadata.is_dir() && depth_left > 0 {
            let path = entry.path();
            if matched {
                found.push(file_item_from_meta(name, path.clone(), &metadata));
            }
            search_recursive(&path, query, found, depth_left - 1, token);
        } else if matched {
            found.push(file_item_from_meta(name, entry.path(), &metadata));
        }
    }
}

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
        let file_path = std::path::PathBuf::from(&path);
        if !is_safe_path(&file_path) {
            return Err("安全限制: 不允许访问网络或共享(UNC)路径。".to_string());
        }
        let file_path = file_path
            .canonicalize()
            .map_err(|e| format!("路径解析失败: {}", e))?;
        if !is_safe_path(&file_path) {
            return Err("安全限制: 路径解析后指向网络、共享或设备路径。".to_string());
        }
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
        // warns about files from the internet and asks for administrator rights.
        open::that(&path_clean).map_err(|e| format!("无法打开文件: {}", e))?;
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
    let resolve = |path: &str| match std::path::Path::new(path).canonicalize() {
        Ok(full) => clean_path_str(full.to_string_lossy().to_string()),
        Err(_) => clean_path_str(path.to_string()),
    };
    apps.iter().any(|app| {
        resolve(&app.path).eq_ignore_ascii_case(path_clean)
            || resolve(&app.target).eq_ignore_ascii_case(path_clean)
    })
}

#[tauri::command]
pub async fn start_bg_capture(app: AppHandle) -> Result<(), String> {
    let window = app
        .get_webview_window("main")
        .ok_or("Main window not found")?;
    let is_visible = window.is_visible().map_err(|e| e.to_string())?;
    if !is_visible {
        return Err("安全限制: 窗口不可见时无法启动后台捕获。".to_string());
    }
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
                    let score = AppKeys::new(&app.name, &app.program).score(&q);
                    (q.is_empty() || score > 0).then_some((Reverse(score), name, &app.path))
                })
                .collect();
            if !q.is_empty() {
                expected.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
            }
            for limit in [Some(0), Some(1), Some(7), Some(100), None] {
                let actual = index.search(query, limit, |_| 0);
                assert_eq!(
                    actual.iter().map(|app| &app.path).collect::<Vec<_>>(),
                    expected
                        .iter()
                        .take(limit.unwrap_or(usize::MAX))
                        .map(|item| item.2)
                        .collect::<Vec<_>>(),
                    "query={query:?}, limit={limit:?}"
                );
            }
        }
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
            let found = index.search("c", None, |path| usage.bonus(path, 0));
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
    fn directory_page_keeps_best_fifty_and_filters_parent() {
        let dir = TestDir::new("page");
        let path = dir.0.to_str().unwrap();
        for i in (0..80).rev() {
            std::fs::write(dir.0.join(format!("Doc{i:02}.TXT")), b"x").unwrap();
        }
        std::fs::create_dir(dir.0.join("zDoc")).unwrap();
        std::fs::create_dir(dir.0.join("node_modules")).unwrap();
        let token = SearchToken::new(&Arc::default());
        let page = list_directory_sync(path, "", &token).unwrap();
        assert_eq!(page.len(), 50);
        assert_eq!(page[0].name, "..");
        // Search skips it, but it is there.
        assert_eq!(page[1].name, "node_modules");
        assert_eq!(page[2].name, "zDoc");
        assert_eq!(page[49].name, "Doc46.TXT");
        let filtered = list_directory_sync(path, "DOC", &token).unwrap();
        assert_eq!(filtered.len(), 50);
        // What starts with the typed text comes before a folder that only
        // contains it.
        assert_eq!(filtered[0].name, "Doc00.TXT");
        assert_eq!(filtered[49].name, "Doc49.TXT");
        assert_eq!(filtered[49].extension, "txt");
        let exact = list_directory_sync(path, "doc48.txt", &token).unwrap();
        assert_eq!(exact[0].name, "Doc48.TXT");
        std::fs::create_dir(dir.0.join(".hidden")).unwrap();
        #[cfg(target_os = "windows")]
        std::process::Command::new("attrib")
            .arg("+h")
            .arg(dir.0.join(".hidden"))
            .status()
            .unwrap();
        let names = |term: &str| -> Vec<String> {
            let items = list_directory_sync(path, term, &token).unwrap();
            items.into_iter().map(|item| item.name).collect()
        };
        assert!(!names("").contains(&".hidden".to_string()));
        assert!(names("hidden").is_empty());
        assert_eq!(names(".HID"), [".hidden"]);
        assert!(list_directory_sync(path, "missing", &token)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn cancelled_search_stops_without_invalidating_next_request() {
        let dir = TestDir::new("cancel");
        let epoch = Arc::default();
        let old = SearchToken::new(&epoch);
        epoch.fetch_add(1, Ordering::Relaxed);
        let current = SearchToken::new(&epoch);
        std::fs::write(dir.0.join("当前.TXT"), b"a").unwrap();
        let mut results = FoundFiles::default();
        search_recursive(&dir.0, "当前", &mut results, 3, &old);
        assert!(results.items.is_empty());
        assert!(list_directory_sync(dir.0.to_str().unwrap(), "", &old)
            .unwrap()
            .is_empty());
        search_recursive(&dir.0, "当前", &mut results, 3, &current);
        assert_eq!(results.items.len(), 1);
        assert_eq!(results.items[0].name, "当前.TXT");
    }

    #[test]
    fn recursive_search_respects_depth_and_exclusions() {
        let dir = TestDir::new("recursive");
        for folder in [
            "a/b/c",
            "a/b/c/d",
            "node_modules",
            "Build",
            ".git",
            "$private",
        ] {
            let nested = dir.0.join(folder);
            std::fs::create_dir_all(&nested).unwrap();
            std::fs::write(nested.join("Match.txt"), b"x").unwrap();
        }
        let token = SearchToken::new(&Arc::default());
        let mut results = FoundFiles::default();
        search_recursive(&dir.0, "match", &mut results, 3, &token);
        assert_eq!(results.items.len(), 1);
        assert!(Path::new(&results.items[0].path).ends_with("a/b/c/Match.txt"));
    }

    #[test]
    fn the_best_file_names_come_first_wherever_they_are() {
        let dir = TestDir::new("rank");
        let nested = dir.0.join("a/b");
        std::fs::create_dir_all(&nested).unwrap();
        for i in 0..45 {
            std::fs::write(dir.0.join(format!("old_xreport{i}.txt")), b"").unwrap();
        }
        for name in ["Report.docx", "report 2025.pdf", "my report.txt"] {
            std::fs::write(nested.join(name), b"").unwrap();
        }
        std::fs::create_dir(nested.join("reports")).unwrap();
        let mut found = FoundFiles::default();
        let token = SearchToken::new(&Arc::default());
        search_recursive(&dir.0, "report", &mut found, 3, &token);
        let best = found.best("report");
        assert_eq!(best.len(), MAX_FILE_RESULTS);
        let names: Vec<_> = best.iter().take(5).map(|item| item.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Report.docx",
                "reports",
                "report 2025.pdf",
                "my report.txt",
                "old_xreport0.txt"
            ]
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn listings_show_junctions_but_recursion_skips_them() {
        let dir = TestDir::new("junction");
        let target = dir.0.join("real");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("Match.txt"), b"x").unwrap();
        // Junctions need no privileges, unlike symbolic links.
        let created = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(dir.0.join("link"))
            .arg(&target)
            .output()
            .unwrap();
        assert!(created.status.success(), "{created:?}");
        let token = SearchToken::new(&Arc::default());
        let listed = list_directory_sync(dir.0.to_str().unwrap(), "link", &token).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "link");
        let preview =
            crate::preview::build_preview(&dir.0, &|entry| visible_entry(entry).is_none()).unwrap();
        assert!(preview.content.lines().any(|line| line.ends_with(" link")));
        let mut results = FoundFiles::default();
        search_recursive(&dir.0, "match", &mut results, 3, &token);
        assert_eq!(results.items.len(), 1);
        assert!(Path::new(&results.items[0].path).ends_with("real/Match.txt"));
    }
}
