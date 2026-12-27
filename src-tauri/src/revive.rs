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
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SHUTTINGDOWN};

/// A page that ends again this soon would only end once more, so it is left
/// alone for a while first.
const PAUSE: Duration = Duration::from_secs(30);

/// How long to wait before bringing the page back; None if that is under way.
/// `last` is when it was, or will be, brought back.
fn wait(last: &mut Instant, now: Instant) -> Option<Duration> {
    if *last > now {
        return None;
    }
    *last = now.max(*last + PAUSE);
    Some(*last - now)
}

pub fn watch(window: &WebviewWindow) {
    let app = window.app_handle().clone();
    // When the page was last brought back; at first, when it was started.
    let last = Mutex::new(Instant::now());
    let browser_gone = Arc::new(AtomicBool::new(false));
    let loading = Arc::new(AtomicBool::new(false));
    let loaded = Arc::clone(&loading);
    let own_window = window.clone();
    let result = window.with_webview(move |webview| {
        let handler = ProcessFailedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else {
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
            // Also for a page that is about to be loaded again.
            browser_gone.fetch_or(restart, Ordering::Relaxed);
            let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(wait) = wait(&mut last, Instant::now()) {
                let (app, loading) = (app.clone(), Arc::clone(&loading));
                let browser_gone = Arc::clone(&browser_gone);
                std::thread::spawn(move || bring_back(app, wait, browser_gone, loading));
            }
            Ok(())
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

fn bring_back(
    app: AppHandle,
    wait: Duration,
    browser_gone: Arc<AtomicBool>,
    loading: Arc<AtomicBool>,
) {
    std::thread::sleep(wait);
    // When the user signs out, WebView2's processes may end first. That is no
    // time to start anything, unless signing out is called off.
    // SAFETY: plain call.
    while unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) } != 0 {
        std::thread::sleep(Duration::from_secs(1));
    }
    let own_app = app.clone();
    let _ = app.run_on_main_thread(move || {
        if browser_gone.load(Ordering::Relaxed) {
            return start_again(&own_app);
        }
        let Some(window) = own_app.get_webview_window("main") else {
            return;
        };
        loading.store(true, Ordering::Relaxed);
        let result = window.with_webview(|webview| {
            // SAFETY: runs on the UI thread that owns the webview.
            let result = unsafe { webview.controller().CoreWebView2().and_then(|w| w.Reload()) };
            if let Err(e) = result {
                eprintln!("[FromZero] Could not load the page again: {e}");
            }
        });
        if let Err(e) = result {
            eprintln!("[FromZero] with_webview failed: {e}");
        }
    });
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
        Ok(child) => {
            eprintln!(
                "[FromZero] Leaving after WebView2 browser failure, replacement PID {}",
                child.id()
            );
            app.cleanup_before_exit();
            std::process::exit(0);
        }
        Err(e) => eprintln!("[FromZero] Could not start again: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_that_ends_too_soon_comes_back_later() {
        let start = Instant::now();
        let after = |seconds| start + Duration::from_secs(seconds);
        let mut last = start;
        // Not at once after the start, but not never either.
        assert_eq!(wait(&mut last, after(10)), Some(Duration::from_secs(20)));
        // More processes end meanwhile.
        assert_eq!(wait(&mut last, after(12)), None);
        assert_eq!(wait(&mut last, after(31)), Some(Duration::from_secs(29)));
        // A day later it comes back at once, and again later if that was no use.
        assert_eq!(wait(&mut last, after(86_400)), Some(Duration::ZERO));
        assert_eq!(
            wait(&mut last, after(86_401)),
            Some(PAUSE - Duration::from_secs(1))
        );
    }
}
