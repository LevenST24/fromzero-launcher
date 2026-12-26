//! Gives the page's memory back while the launcher sits hidden in the tray.
//!
//! The page keeps running, so the hotkey and list updates work as before;
//! WebView2 only drops caches and lets its processes' memory be paged out.

use std::sync::Mutex;
use std::time::Duration;
use tauri::WebviewWindow;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2_19, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
};
use windows::core::Interface;

/// Long enough that opening the launcher a few times in a row never waits for
/// memory to come back.
const DELAY: Duration = Duration::from_secs(30);

/// Only the most recent rest may put the page into low memory mode. Aborting
/// the timer alone cannot cancel work already queued on the UI thread.
#[derive(Default)]
struct Idle {
    generation: u64,
    timer: Option<tauri::async_runtime::JoinHandle<()>>,
    low: bool,
}

impl Idle {
    fn cancel(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        if let Some(timer) = self.timer.take() {
            timer.abort();
        }
    }

    fn begin_rest(&mut self, generation: u64) -> bool {
        if self.generation != generation || self.low {
            return false;
        }
        self.low = true;
        true
    }
}

fn idle() -> std::sync::MutexGuard<'static, Idle> {
    static IDLE: Mutex<Idle> = Mutex::new(Idle {
        generation: 0,
        timer: None,
        low: false,
    });
    IDLE.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub fn wake(window: &WebviewWindow) {
    let mut state = idle();
    state.cancel();
    if state.low {
        drop(state);
        set_level(window, None);
    }
}

pub fn rest(window: &WebviewWindow) {
    let mut state = idle();
    state.cancel();
    let generation = state.generation;
    let window = window.clone();
    state.timer = Some(tauri::async_runtime::spawn(async move {
        tokio::time::sleep(DELAY).await;
        if idle().generation == generation && !window.is_visible().unwrap_or(true) {
            crate::native_glass::trim();
            set_level(&window, Some(generation));
        }
    }));
}

fn set_level(window: &WebviewWindow, rest: Option<u64>) {
    let main = window.clone();
    let result = window.with_webview(move |webview| {
        let level = if let Some(generation) = rest {
            if main.is_visible().unwrap_or(true) || !idle().begin_rest(generation) {
                return;
            }
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
        } else {
            if !idle().low {
                return;
            }
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
        };
        // SAFETY: runs on the UI thread that owns the webview. Runtimes too
        // old for this interface keep their memory.
        let result = unsafe {
            webview
                .controller()
                .CoreWebView2()
                .and_then(|w| w.cast::<ICoreWebView2_19>())
                .and_then(|w| w.SetMemoryUsageTargetLevel(level))
        };
        // Retry a failed wake on the next focus event. Do not mark a failed
        // low-memory request as applied.
        match result {
            Ok(()) => idle().low = rest.is_some(),
            Err(e) => {
                idle().low = rest.is_none();
                eprintln!("[FromZero] Webview memory level unchanged: {e}");
            }
        }
    });
    if let Err(e) = result {
        eprintln!("[FromZero] with_webview failed: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancellation_releases_what_the_timer_holds() {
        // A detached task would keep the sender (and, in the launcher, the
        // window) until the full delay expired.
        let (held, released) = std::sync::mpsc::channel::<()>();
        let timer = tauri::async_runtime::spawn(async move {
            tokio::time::sleep(DELAY).await;
            drop(held);
        });
        let mut state = Idle {
            timer: Some(timer),
            ..Idle::default()
        };
        state.cancel();
        assert!(state.timer.is_none());
        assert_eq!(
            released.recv_timeout(Duration::from_secs(5)),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
        );
    }

    #[test]
    fn a_queued_countdown_cannot_put_a_new_summon_to_sleep() {
        let mut state = Idle::default();
        let queued = state.generation;
        state.cancel();
        assert!(!state.begin_rest(queued));
        assert!(!state.low);
        assert!(state.begin_rest(state.generation));
        assert!(!state.begin_rest(state.generation));
    }
}
