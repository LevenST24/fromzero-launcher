//! Gives the page's memory back while the launcher sits hidden in the tray.
//!
//! The page keeps running, so the hotkey and list updates work as before;
//! WebView2 lowers its renderer footprint. Windows can also reclaim resident
//! pages of this WebView's GPU process without tearing down the glass layer.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::Mutex;
use std::time::Duration;
use tauri::WebviewWindow;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2Environment8, ICoreWebView2_19, ICoreWebView2_2,
    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
    COREWEBVIEW2_PROCESS_KIND, COREWEBVIEW2_PROCESS_KIND_GPU,
};
use windows::core::Interface;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::ProcessStatus::{
    K32EmptyWorkingSet, K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX2,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA,
};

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

    fn begin_wake(&mut self) -> bool {
        self.cancel();
        // Keep low set until WebView2 confirms the change, so a failed
        // request can be retried by the next focus event.
        self.low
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

/// Whether the page was in low-memory mode when the summon began. Inspect
/// it under the same lock as cancellation, before set_level can clear it.
pub fn wake(window: &WebviewWindow) -> bool {
    let was_low = idle().begin_wake();
    if was_low {
        set_level(window, None);
    }
    was_low
}

pub fn rest(window: &WebviewWindow) {
    let mut state = idle();
    state.cancel();
    let generation = state.generation;
    let window = window.clone();
    state.timer = Some(tauri::async_runtime::spawn(async move {
        tokio::time::sleep(DELAY).await;
        if idle().generation == generation && !window.is_visible().unwrap_or(true) {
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
            Ok(()) => {
                idle().low = rest.is_some();
                if let Some(generation) = rest {
                    let environment = unsafe {
                        webview
                            .controller()
                            .CoreWebView2()
                            .and_then(|w| w.cast::<ICoreWebView2_2>())
                            .and_then(|w| w.Environment())
                            .and_then(|e| e.cast::<ICoreWebView2Environment8>())
                    };
                    if let Ok(environment) = environment {
                        trim_gpu(&environment, &main, generation);
                    }
                }
            }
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

/// Only the GPU process reported by our own WebView2 environment. The
/// browser stays warm for input and IPC. Older runtimes can skip this.
fn gpu_pid(environment: &ICoreWebView2Environment8) -> Option<u32> {
    // SAFETY: WebView2 calls stay on the UI thread, with live out parameters.
    unsafe {
        let processes = environment.GetProcessInfos().ok()?;
        let mut count = 0;
        processes.Count(&mut count).ok()?;
        for index in 0..count {
            let process = processes.GetValueAtIndex(index).ok()?;
            let mut kind = COREWEBVIEW2_PROCESS_KIND::default();
            process.Kind(&mut kind).ok()?;
            if kind == COREWEBVIEW2_PROCESS_KIND_GPU {
                let mut pid = 0;
                process.ProcessId(&mut pid).ok()?;
                return u32::try_from(pid).ok().filter(|id| *id != 0);
            }
        }
    }
    None
}

fn should_trim(state: &Idle, generation: u64, private_resident: usize) -> bool {
    // A freshly used GPU process held ~30 MiB here, ~10 MiB after waking.
    // Leave the hot pages alone when Windows has already reclaimed the rest.
    state.low && state.generation == generation && private_resident >= 20 * 1024 * 1024
}

fn trim_gpu(environment: &ICoreWebView2Environment8, window: &WebviewWindow, generation: u64) {
    let Some(pid) = gpu_pid(environment) else {
        return;
    };
    let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_QUOTA;
    // SAFETY: the owned handle pins the process identity. Check the WebView's
    // list again after opening it in case the GPU process was replaced.
    let Ok(handle) = (unsafe { OpenProcess(access, false, pid) }) else {
        return;
    };
    let process = unsafe { OwnedHandle::from_raw_handle(handle.0) };
    let mut counters = PROCESS_MEMORY_COUNTERS_EX2 {
        cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32,
        ..Default::default()
    };
    // SAFETY: EX2 starts with PROCESS_MEMORY_COUNTERS. Pass its full size.
    let read = unsafe { K32GetProcessMemoryInfo(handle, (&raw mut counters).cast(), counters.cb) };
    if !read.as_bool()
        || gpu_pid(environment) != Some(pid)
        || window.is_visible().unwrap_or(true)
        || !should_trim(&idle(), generation, counters.PrivateWorkingSetSize)
    {
        return;
    }
    // This call can take a few milliseconds. Keep it off the UI thread and
    // recheck the ticket if the worker had to wait. It sets no permanent
    // limit and leaves committed memory and native D3D resources intact.
    tauri::async_runtime::spawn_blocking(move || {
        if !should_trim(&idle(), generation, counters.PrivateWorkingSetSize) {
            return;
        }
        // SAFETY: the same owned process handle stays live for the call.
        unsafe {
            let _ = K32EmptyWorkingSet(HANDLE(process.as_raw_handle()));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_large_gpu_working_set_in_the_same_rest_is_trimmed() {
        let mut state = Idle::default();
        let first = state.generation;
        let large = 30 * 1024 * 1024;
        assert!(!should_trim(&state, first, large));
        assert!(state.begin_rest(first));
        assert!(!should_trim(&state, first, 10 * 1024 * 1024));
        assert!(should_trim(&state, first, large));
        state.cancel();
        assert!(!should_trim(&state, first, large));
    }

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
    fn first_summon_distinguishes_an_expired_rest_from_a_pending_timer() {
        let mut state = Idle::default();
        let queued = state.generation;
        assert!(!state.begin_wake());
        assert!(!state.begin_rest(queued));

        let expired = state.generation;
        assert!(state.begin_rest(expired));
        assert!(state.begin_wake());
        assert_ne!(state.generation, expired);
        assert!(state.begin_wake()); // A failed wake can be retried.
        state.low = false; // WebView2 accepted the normal level.
        assert!(!state.begin_wake());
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
