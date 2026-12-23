//! Brings the page back when one of WebView2's processes ends unexpectedly.
//! The launcher runs for weeks; without this it would show an error page, or
//! nothing at all, until someone quits it and starts it again.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager, WebviewWindow};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC, COREWEBVIEW2_PROCESS_FAILED_KIND,
    COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED,
    COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED,
};
use webview2_com::{NavigationCompletedEventHandler, ProcessFailedEventHandler};

/// A page that ends again this soon would only end once more.
const PAUSE: Duration = Duration::from_secs(30);

pub fn watch(window: &WebviewWindow) {
    let app = window.app_handle().clone();
    // When the page was last brought back; at first, when it was started.
    let last = Mutex::new(Instant::now());
    let loading = Arc::new(AtomicBool::new(false));
    let loaded = Arc::clone(&loading);
    let own_window = window.clone();
    let result = window.with_webview(move |webview| {
        let handler = ProcessFailedEventHandler::create(Box::new(move |webview, args| {
            let Some((webview, args)) = webview.zip(args) else {
                return Ok(());
            };
            let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
            // SAFETY: `kind` outlives the call.
            unsafe { args.ProcessFailedKind(&mut kind) }?;
            eprintln!("[FromZero] A WebView2 process ended, kind {}", kind.0);
            // WebView2 replaces the others itself.
            let restart = kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED;
            if !restart && kind != COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED {
                return Ok(());
            }
            let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
            if last.elapsed() < PAUSE {
                return Ok(());
            }
            *last = Instant::now();
            if restart {
                start_again(&app);
            }
            loading.store(true, Ordering::Relaxed);
            // SAFETY: runs on the UI thread that owns the webview.
            unsafe { webview.Reload() }
        }));
        // The keyboard was in the page that ended; hand it to the new one.
        let controller = webview.controller();
        let focus = NavigationCompletedEventHandler::create(Box::new(move |_, _| {
            if loaded.swap(false, Ordering::Relaxed) && own_window.is_focused().unwrap_or(false) {
                // SAFETY: as above.
                unsafe { controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC) }?;
            }
            Ok(())
        }));
        let mut token = 0;
        // SAFETY: as above; the webview keeps the handlers.
        let result = unsafe {
            webview.controller().CoreWebView2().and_then(|w| {
                w.add_ProcessFailed(&handler, &mut token)?;
                w.add_NavigationCompleted(&focus, &mut token)
            })
        };
        if let Err(e) = result {
            eprintln!("[FromZero] Not watching for WebView2 failures: {e}");
        }
    });
    if let Err(e) = result {
        eprintln!("[FromZero] with_webview failed: {e}");
    }
}

/// Without its browser process the webview is gone for good, and only a new
/// launcher gets another. It stays hidden if this one was.
fn start_again(app: &AppHandle) {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let shown = app
        .get_webview_window("main")
        .is_some_and(|w| w.is_visible().unwrap_or(false));
    // Or the new one would find this one still there and leave.
    tauri_plugin_single_instance::destroy(app);
    let mut command = std::process::Command::new(exe);
    if !shown {
        command.arg("--autostart");
    }
    match command.spawn() {
        Ok(_) => {
            app.cleanup_before_exit();
            std::process::exit(0);
        }
        Err(e) => eprintln!("[FromZero] Could not start again: {e}"),
    }
}
