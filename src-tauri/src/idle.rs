//! Gives the page's memory back while the launcher sits hidden in the tray.
//!
//! The page keeps running, so the hotkey and list updates work as before;
//! WebView2 only drops caches and lets its processes' memory be paged out.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tauri::WebviewWindow;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2_19, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL,
    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
};
use windows::core::Interface;

/// Long enough that opening the launcher a few times in a row never waits for
/// memory to come back.
const DELAY: Duration = Duration::from_secs(30);

/// Bumped by every use, so that an older countdown does nothing.
static USES: AtomicU64 = AtomicU64::new(0);

/// The launcher is in use again.
pub fn wake(window: &WebviewWindow) {
    USES.fetch_add(1, Ordering::AcqRel);
    set_level(window, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL);
}

/// The launcher lost focus or started hidden: save memory if it is still
/// hidden after `DELAY`.
pub fn rest(window: &WebviewWindow) {
    let uses = USES.fetch_add(1, Ordering::AcqRel) + 1;
    let window = window.clone();
    std::thread::spawn(move || {
        std::thread::sleep(DELAY);
        if USES.load(Ordering::Acquire) == uses && !window.is_visible().unwrap_or(true) {
            set_level(&window, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW);
        }
    });
}

fn set_level(window: &WebviewWindow, level: COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL) {
    let result = window.with_webview(move |webview| {
        // SAFETY: runs on the UI thread that owns the webview. Runtimes too
        // old for this interface keep their memory.
        let result = unsafe {
            webview
                .controller()
                .CoreWebView2()
                .and_then(|w| w.cast::<ICoreWebView2_19>())
                .and_then(|w| w.SetMemoryUsageTargetLevel(level))
        };
        if let Err(e) = result {
            eprintln!("[FromZero] Webview memory level unchanged: {e}");
        }
    });
    if let Err(e) = result {
        eprintln!("[FromZero] with_webview failed: {e}");
    }
}
