mod capture;
mod commands;
#[cfg(any(target_os = "windows", test))]
mod environment;
#[cfg(target_os = "windows")]
mod idle;
mod indexer;
mod libraries;
mod matching;
#[cfg(target_os = "windows")]
mod native_glass;
mod nicknames;
mod order;
mod preview;
#[cfg(target_os = "windows")]
mod revive;
mod settings;
mod shared_frame;
#[cfg(target_os = "windows")]
mod shell;
#[cfg(any(target_os = "windows", test))]
mod summon;
#[cfg(target_os = "windows")]
mod text_size;
mod usage;
mod walk;

use crate::commands::AppState;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{include_image, Manager, WebviewWindow};

/// What a left click on the tray icon does. A click takes the focus from the
/// launcher, which then puts itself away: that click was meant to close it.
#[derive(Default)]
struct TrayClicks {
    focus_lost: Option<Instant>,
    double: bool,
}

impl TrayClicks {
    /// Whether to show the launcher (true) or put it away.
    fn released(&mut self, focused: bool) -> bool {
        // Windows reports a double click as click, double click, click.
        if std::mem::take(&mut self.double) {
            return true;
        }
        let just_open = self
            .focus_lost
            .is_some_and(|at| at.elapsed() < Duration::from_millis(500));
        !(focused || just_open)
    }
}

static TRAY_CLICKS: Mutex<TrayClicks> = Mutex::new(TrayClicks {
    focus_lost: None,
    double: false,
});

/// The user started the launcher again before its window was there: right after
/// login, WebView2 can take seconds. The start at login shows it then.
static ASKED_FOR: AtomicBool = AtomicBool::new(false);

fn setup_tray(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let handle = app.handle();

    let quit_i = MenuItem::with_id(handle, "quit", "退出 FromZero Launcher", true, None::<&str>)?;
    let show_i = MenuItem::with_id(handle, "show", "呼出启动器", true, None::<&str>)?;
    let menu = Menu::with_items(handle, &[&show_i, &quit_i])?;

    let state = handle.state::<AppState>();
    let tooltip = commands::shortcut_status(state.clone()).tray_tooltip();
    let screen = app.primary_monitor().ok().flatten();
    let scale = screen.map_or(1.0, |s| s.scale_factor());
    let tray = TrayIconBuilder::new()
        .icon(tray_image(scale))
        .tooltip(tooltip)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "quit" => {
                app.exit(0);
            }
            "show" => {
                if let Some(window) = app.get_webview_window("main") {
                    crate::commands::show_and_focus_window(&window);
                }
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            let Some(window) = tray.app_handle().get_webview_window("main") else {
                return;
            };
            let Ok(mut clicks) = TRAY_CLICKS.lock() else {
                return;
            };
            match event {
                TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                } => clicks.double = true,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } => {
                    let show = clicks.released(window.is_focused().unwrap_or(false));
                    drop(clicks);
                    if show {
                        crate::commands::show_and_focus_window(&window);
                    } else {
                        let _ = window.hide();
                    }
                }
                _ => {}
            }
        })
        .build(app)?;

    if let Some(window) = app.get_webview_window("main") {
        window.on_window_event(|event| {
            if let tauri::WindowEvent::Focused(false) = event {
                if let Ok(mut clicks) = TRAY_CLICKS.lock() {
                    clicks.focus_lost = Some(Instant::now());
                }
            }
        });
    }

    // Store tray icon in managed state to extend its lifetime and prevent garbage collection drop
    if let Ok(mut tray_guard) = state.tray.lock() {
        *tray_guard = Some(tray);
    }

    Ok(())
}

/// The tray icon at the size this screen shows it. Every size is a drawing of
/// its own: the large one shrunk to 16 pixels is a blur.
fn tray_image(scale: f64) -> Image<'static> {
    let shown = (16.0 * scale).round() as u32;
    let largest = include_image!("icons/tray/64.png");
    [
        include_image!("icons/tray/16.png"),
        include_image!("icons/tray/20.png"),
        include_image!("icons/tray/24.png"),
        include_image!("icons/tray/32.png"),
        include_image!("icons/tray/40.png"),
        include_image!("icons/tray/48.png"),
    ]
    .into_iter()
    .find(|image| image.width() >= shown)
    .unwrap_or(largest)
}

/// WebView2 is a browser and has its keys: F5 reloads the page, Ctrl+P prints
/// it, Ctrl+F opens a find bar. Copy, paste and undo keep working.
#[cfg(target_os = "windows")]
fn turn_off_browser_keys(window: &WebviewWindow) {
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Settings3;
    use windows::core::Interface;
    let _ = window.with_webview(|webview| {
        // SAFETY: runs on the UI thread that owns the webview.
        let result = unsafe {
            webview
                .controller()
                .CoreWebView2()
                .and_then(|w| w.Settings())
                .and_then(|s| s.cast::<ICoreWebView2Settings3>())
                .and_then(|s| s.SetAreBrowserAcceleratorKeysEnabled(false))
        };
        if let Err(e) = result {
            eprintln!("[FromZero] Browser keys stay on: {e}");
        }
    });
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        // Must be the first plugin: a second launch exits immediately and
        // focuses the existing window instead of stealing the global hotkey
        // (a duplicate instance previously failed registration and silently
        // persisted the fallback shortcut).
        .plugin(tauri_plugin_single_instance::init(
            |app, _args, _cwd| match app.get_webview_window("main") {
                Some(window) => commands::show_and_focus_window(&window),
                None => ASKED_FOR.store(true, Ordering::Relaxed),
            },
        ))
        // The native glass's GPU device is made while Tauri builds the window
        // and its WebView2 (after the single-instance check: a second launch
        // has exited by then).
        .plugin(
            tauri::plugin::Builder::<tauri::Wry, ()>::new("glass-device")
                .setup(|_app, _api| {
                    #[cfg(target_os = "windows")]
                    native_glass::prepare();
                    Ok(())
                })
                .build(),
        )
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--autostart"]),
        ))
        // Fallback frame transport (used only until the page has received the
        // zero-copy shared buffer, or on WebView2 runtimes without it).
        // Asynchronous so the multi-MB body copy never blocks the UI thread.
        .register_asynchronous_uri_scheme_protocol("bgframe", |_ctx, request, responder| {
            let since_seq: Option<u64> = request.uri().query().and_then(|q| {
                q.split('&')
                    .find(|pair| pair.starts_with("since="))
                    .and_then(|pair| pair.split('=').nth(1))
                    .and_then(|val| val.parse::<u64>().ok())
            });
            tauri::async_runtime::spawn_blocking(move || {
                let empty = || {
                    tauri::http::Response::builder()
                        .status(204)
                        .header("Access-Control-Allow-Origin", "*")
                        .body(Vec::new())
                        .unwrap()
                };
                let frame_opt = crate::capture::LATEST_FRAME
                    .lock()
                    .ok()
                    .and_then(|guard| guard.clone());
                let response = match frame_opt {
                    Some(f) if since_seq.map_or(true, |since| f.seq > since) => {
                        tauri::http::Response::builder()
                            .header("Content-Type", "application/octet-stream")
                            .header("Cache-Control", "no-store")
                            .header("X-Frame-Width", f.w.to_string())
                            .header("X-Frame-Height", f.h.to_string())
                            .header("X-Frame-Seq", f.seq.to_string())
                            .header("Access-Control-Allow-Origin", "*")
                            .header(
                                "Access-Control-Expose-Headers",
                                "X-Frame-Width, X-Frame-Height, X-Frame-Seq",
                            )
                            .body((*f.data).clone())
                            .unwrap()
                    }
                    _ => empty(),
                };
                responder.respond(response);
            });
        })
        .manage(AppState {
            apps: Mutex::default(),
            usage: Mutex::default(),
            refresh_lock: Mutex::new(()),
            scanned: Mutex::new(None),
            search_epoch: Default::default(),
            walks: Mutex::default(),
            settings_lock: Mutex::new(()),
            shortcut: Mutex::default(),
            tray: Mutex::new(None),
            pending_program: Mutex::new(None),
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_settings,
            commands::update_settings,
            commands::shortcut_status,
            commands::record_shortcut,
            commands::bump_recent_app,
            commands::scan_apps,
            commands::search_apps,
            commands::launch_app,
            commands::open_folder,
            commands::show_in_folder,
            commands::open_search,
            commands::execute_sys_command,
            commands::debug_log,
            commands::list_directory,
            commands::expand_variables,
            commands::search_files,
            commands::cancel_file_search,
            commands::get_file_preview,
            commands::read_preview_bytes,
            commands::open_file,
            commands::start_bg_capture,
            commands::stop_bg_capture,
            commands::set_capture_fps,
            commands::ack_shared_frame_buffer,
            commands::request_shared_frame_buffer,
            commands::glass_backend,
            commands::set_native_glass_params,
        ])
        .setup(|app| {
            let Some(window) = app.get_webview_window("main") else {
                eprintln!("[FromZero] Error: Main window not found during setup");
                return Err(Box::from("Main window not found during setup"));
            };

            let main_window = window.clone();
            let files_app = window.clone();
            window.on_window_event(move |event| match event {
                tauri::WindowEvent::Focused(focused) => {
                    if !*focused {
                        crate::capture::stop();
                        commands::forget_files(files_app.app_handle());
                    }
                    #[cfg(target_os = "windows")]
                    if !*focused {
                        idle::rest(&main_window);
                    } else if main_window.is_visible().unwrap_or(true) {
                        // WebView2 also takes focus once while it loads hidden
                        // at autostart; that is not a use.
                        idle::wake(&main_window);
                    }
                }
                tauri::WindowEvent::CloseRequested { api, .. } => {
                    // Alt+F4 puts the launcher away like Esc. Closing its only
                    // window would end the program, and the hotkey with it;
                    // that is what 退出 in the tray menu is for.
                    api.prevent_close();
                    let _ = main_window.hide();
                }
                tauri::WindowEvent::Destroyed => crate::capture::stop(),
                _ => {}
            });

            // From here on, changes to the user's variables are noticed.
            #[cfg(target_os = "windows")]
            std::thread::spawn(environment::follow);

            // 1. Load settings
            #[cfg_attr(not(target_os = "windows"), allow(unused_mut))]
            let mut settings = settings::load_settings(app.handle());
            crate::capture::CAPTURE_FPS.store(
                settings.glass_settings.glass_fps as u32,
                std::sync::atomic::Ordering::Relaxed,
            );

            *app.state::<AppState>().usage.lock().unwrap() = usage::Usage::load(app.handle());

            // 1.5. Clear old low-res icon cache to force extraction of high-res icons
            let cache_dir = app.path().app_cache_dir().unwrap_or_default();
            if !cache_dir.as_os_str().is_empty() {
                let version_file = cache_dir.join("icon_version.txt");
                let mut needs_clear = true;
                if version_file.exists() {
                    if let Ok(v) = std::fs::read_to_string(&version_file) {
                        if v.trim() == "256" {
                            needs_clear = false;
                        }
                    }
                }
                if needs_clear {
                    let icons_dir = cache_dir.join("icons");
                    let _ = std::fs::remove_dir_all(&icons_dir);
                    let _ = std::fs::create_dir_all(&cache_dir);
                    let _ = std::fs::write(&version_file, "256");
                    eprintln!("[FromZero] Cleared old low-res icons cache.");
                }
            }

            // 2. Refresh registry autostart registration if enabled to cure path
            // drifts. Not when the user switched it off in Windows: registering
            // again would switch it back on, so the setting follows Windows.
            #[cfg(target_os = "windows")]
            if settings.autostart && settings::startup_disabled_in_windows(&app.package_info().name)
            {
                settings.autostart = false;
                if let Err(e) = settings::save_settings(app.handle(), &settings) {
                    eprintln!("[FromZero] Failed to save settings: {e}");
                }
            }
            if settings.autostart {
                if let Err(e) = settings::apply_autostart_setting(app.handle(), true) {
                    eprintln!("[FromZero] ✗ {e}");
                }
            }

            // 3. Register global shortcut from settings
            eprintln!("[FromZero] Registering shortcut: {}", settings.shortcut);
            commands::bind_saved_shortcut(app.handle(), &settings.shortcut);

            // 4. Configure System Tray
            setup_tray(app)?;

            // 4.5. Window chrome, capture exclusion and the native glass layer,
            // all before the window is first shown.
            // DWMWCP_DONOTROUND: the glass shader shapes the corners itself.
            // DwmExtendFrameIntoClientArea is NOT used (causes caption buttons
            // on borderless windows).
            #[cfg(target_os = "windows")]
            {
                turn_off_browser_keys(&window);
                remove_dwm_border(&window);
                exclude_from_capture(&window);
                let w = window.clone();
                std::thread::spawn(move || {
                    let mut free = false;
                    loop {
                        std::thread::sleep(std::time::Duration::from_millis(15));
                        let want = std::path::Path::new("C:\\fzshot\\free").exists();
                        if want == free {
                            continue;
                        }
                        free = want;
                        if want {
                            native_glass::HELD.store(true, std::sync::atomic::Ordering::Release);
                            std::thread::sleep(std::time::Duration::from_millis(60));
                            show_to_capture(&w);
                            let _ = std::fs::write("C:\\fzshot\\ready", "x");
                        } else {
                            exclude_from_capture(&w);
                            std::thread::sleep(std::time::Duration::from_millis(60));
                            native_glass::HELD.store(false, std::sync::atomic::Ordering::Release);
                            let _ = std::fs::remove_file("C:\\fzshot\\ready");
                        }
                    }
                });
                text_size::follow(&window);
                // The first glass; the page keeps it in step from then on.
                let theme = match settings.theme.as_str() {
                    "system" if matches!(window.theme(), Ok(tauri::Theme::Light)) => "light",
                    theme => theme,
                };
                let params =
                    native_glass::GlassParams::from_settings(&settings.glass_settings, theme);
                match native_glass::init(&window, params) {
                    Ok(()) => eprintln!("[FromZero] ✓ Native glass layer attached"),
                    Err(e) => {
                        eprintln!("[FromZero] Native glass unavailable, using WebGL glass: {e}")
                    }
                }
                revive::watch(&window);
            }

            // 5. Silent Boot/Tray Boot Implementation
            let args: Vec<String> = std::env::args().collect();
            let is_autostart = args.iter().any(|arg| arg == "--autostart");

            if !is_autostart || ASKED_FOR.load(Ordering::Relaxed) {
                eprintln!("[FromZero] Showing window...");
                commands::show_and_focus_window(&window);
            } else {
                eprintln!(
                    "[FromZero] Booted silently via autostart. Window remains hidden in tray."
                );
                #[cfg(target_os = "windows")]
                idle::rest(&window);
            }

            eprintln!("[FromZero] ✓ Setup complete");
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(target_os = "windows")]
fn remove_dwm_border(window: &WebviewWindow) {
    use windows::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE,
        DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
    };
    let Ok(hwnd) = window.hwnd() else {
        return;
    };
    for (what, attribute, value) in [
        (
            "rounding",
            DWMWA_WINDOW_CORNER_PREFERENCE,
            DWMWCP_DONOTROUND.0 as u32,
        ),
        ("border color", DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE),
    ] {
        // SAFETY: `value` outlives the call, and its real length is given.
        // Windows 10 knows neither attribute, and says so.
        match unsafe { DwmSetWindowAttribute(hwnd, attribute, (&raw const value).cast(), 4) } {
            Ok(()) => eprintln!("[FromZero] ✓ Native DWM {what} removed"),
            Err(e) => eprintln!("[FromZero] DWM {what} removal failed: {e}"),
        }
    }
}

/// Leaves the launcher out of pictures of the screen, so that the glass does
/// not see itself. Before Windows 11 this holds only until the window is
/// hidden: shown again, it is a black area in them (seen on Server 2022).
/// Setting it anew before it is shown helps, if it was off in between.
#[cfg(target_os = "windows")]
fn exclude_from_capture(window: &WebviewWindow) {
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_NONE,
    };
    if let Ok(hwnd) = window.hwnd() {
        // SAFETY: plain calls on the launcher's own window.
        let result = unsafe {
            if native_glass::is_windows_10() {
                let _ = SetWindowDisplayAffinity(hwnd, WDA_NONE);
            }
            SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)
        };
        if let Err(e) = result {
            eprintln!("[FromZero] Warning: SetWindowDisplayAffinity failed: {e}");
        }
    }
}

#[cfg(target_os = "windows")]
fn show_to_capture(window: &WebviewWindow) {
    extern "system" {
        fn SetWindowDisplayAffinity(hwnd: *mut std::ffi::c_void, affinity: u32) -> i32;
    }
    if let Ok(hwnd) = window.hwnd() {
        unsafe { SetWindowDisplayAffinity(hwnd.0, 0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_on_the_tray_icon_opens_or_closes() {
        let mut clicks = TrayClicks::default();
        assert!(clicks.released(false));
        assert!(!clicks.released(true));
        // The click itself took the focus away.
        clicks.focus_lost = Some(Instant::now());
        assert!(!clicks.released(false));
        clicks.focus_lost = Instant::now().checked_sub(Duration::from_secs(1));
        assert!(clicks.released(false));
        // Two clicks at once open it too, though the first already did.
        clicks.double = true;
        clicks.focus_lost = Some(Instant::now());
        assert!(clicks.released(false));
        assert!(!clicks.double);
    }

    #[test]
    fn the_tray_icon_is_the_one_drawn_for_the_screen() {
        for (scale, width) in [(1.0, 16), (1.25, 20), (1.5, 24), (1.75, 32), (2.0, 32)] {
            assert_eq!(tray_image(scale).width(), width);
        }
        assert_eq!(tray_image(5.0).width(), 64);
    }
}
