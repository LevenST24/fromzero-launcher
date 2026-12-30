//! Follows the text size chosen in Windows (Settings > Accessibility).
//!
//! WebView2 draws the page larger by that factor and leaves the window alone,
//! which then holds only part of the page, and the native glass, which knows
//! the screen's scale only, misses the search bar. So the window grows along,
//! as far as the screen has room.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use tauri::{LogicalSize, Manager, PhysicalPosition, PhysicalSize, WebviewWindow};
use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Controller3;
use windows::core::Interface;
use windows::UI::ViewManagement::UISettings;

/// The text size and the size of the page on screen that were last applied.
static APPLIED: Mutex<(f64, f64)> = Mutex::new((1.0, 1.0));

/// CSS px that the window grows by while there is a preview.
const PREVIEW_ROOM: f64 = 220.0;
static WIDE: AtomicBool = AtomicBool::new(false);

/// How much larger a CSS px is than the screen's scale alone makes it.
pub fn page_scale() -> f32 {
    APPLIED.lock().unwrap_or_else(|e| e.into_inner()).1 as f32
}

/// The text size, if the page is drawn with it already: WebView2 takes a moment
/// to notice a new one, and to follow the window to another screen.
fn text_size(window: &WebviewWindow) -> Option<f64> {
    /// The screen's scale times the text size.
    static DRAWN: Mutex<f64> = Mutex::new(0.0);
    let read = window.with_webview(|webview| {
        let mut drawn = 0.0;
        // SAFETY: runs on the UI thread that owns the webview.
        let result = unsafe {
            webview
                .controller()
                .cast::<ICoreWebView2Controller3>()
                .and_then(|c| c.RasterizationScale(&mut drawn))
        };
        if result.is_ok() {
            *DRAWN.lock().unwrap_or_else(|e| e.into_inner()) = drawn;
        }
    });
    read.ok()?;
    let text = UISettings::new().and_then(|s| s.TextScaleFactor()).ok()?;
    let drawn = *DRAWN.lock().unwrap_or_else(|e| e.into_inner());
    let screen = window.scale_factor().ok()?;
    ((drawn / screen / text - 1.0).abs() < 0.02).then_some(text)
}

/// Fit the window to the text size and the screen's scale. Called while it is
/// still hidden.
pub fn follow(window: &WebviewWindow) {
    let config = window.app_handle().config();
    let (Some(base), Ok(Some(screen))) = (config.app.windows.first(), window.current_monitor())
    else {
        return;
    };
    if let Some(text) = text_size(window) {
        let room = screen
            .work_area()
            .size
            .to_logical::<f64>(screen.scale_factor());
        let scale = fitting(text, (base.width, base.height), (room.width, room.height));
        let mut applied = APPLIED.lock().unwrap_or_else(|e| e.into_inner());
        if *applied != (text, scale) {
            *applied = (text, scale);
            drop(applied);
            // Where the screen has no room for the whole text size, the page
            // gives way.
            let _ = window.set_zoom(scale / text);
        }
    }
    let room = screen.work_area().size.to_logical(screen.scale_factor());
    let size = window_size((base.width, base.height), room);
    // The screen's scale may have changed. With "show window contents while
    // dragging" off, as "adjust for best performance" leaves it, tao
    // does not resize the window then, and the page is cut off.
    let (Ok(now), Ok(factor)) = (window.inner_size(), window.scale_factor()) else {
        return;
    };
    if !same_size(now, size.to_physical(factor)) {
        let _ = window.set_size(size);
        let _ = window.center();
    }
}

/// The size for the page as it is now. Without room on the screen for the
/// preview's part, the window stays as narrow as ever.
fn window_size(base: (f64, f64), room: LogicalSize<f64>) -> LogicalSize<f64> {
    let scale = f64::from(page_scale());
    let wide = (base.0 + PREVIEW_ROOM) * scale;
    let width = if WIDE.load(Ordering::Relaxed) && wide <= room.width {
        wide
    } else {
        base.0 * scale
    };
    LogicalSize::new(width, base.1 * scale)
}

/// Make room for a preview beside the list, or take it back. In one step: the
/// native glass builds its layer anew for every size. Its left edge stays, so
/// that the list does not move, unless the screen ends on the right.
#[tauri::command]
pub fn set_preview_room(window: WebviewWindow, wide: bool) {
    // The WebGL glass is made for one size only.
    if !crate::native_glass::is_ready() || WIDE.swap(wide, Ordering::Relaxed) == wide {
        return;
    }
    let config = window.app_handle().config();
    let (Some(base), Ok(Some(screen))) = (config.app.windows.first(), window.current_monitor())
    else {
        return;
    };
    let area = screen.work_area();
    let factor = screen.scale_factor();
    let size = window_size((base.width, base.height), area.size.to_logical(factor));
    if !window.is_visible().unwrap_or(false) {
        let _ = window.set_size(size);
        let _ = window.center();
        return;
    }
    let end = area.position.x + area.size.width as i32;
    let width = size.to_physical::<u32>(factor).width as i32;
    if let Ok(position) = window.outer_position() {
        let x = position.x.min(end - width).max(area.position.x);
        if x != position.x {
            let _ = window.set_position(PhysicalPosition::new(x, position.y));
        }
    }
    let _ = window.set_size(size);
}

/// Up to rounding, as a change of the scale rounds too.
fn same_size(a: PhysicalSize<u32>, b: PhysicalSize<u32>) -> bool {
    a.width.abs_diff(b.width) <= 2 && a.height.abs_diff(b.height) <= 2
}

fn fitting(text: f64, base: (f64, f64), room: (f64, f64)) -> f64 {
    text.min(room.0 / base.0).min(room.1 / base.1).max(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_grows_with_the_text_as_far_as_the_screen_allows() {
        let window = (640.0, 450.0);
        assert_eq!(fitting(1.0, window, (1920.0, 1040.0)), 1.0);
        assert_eq!(fitting(1.5, window, (1920.0, 1040.0)), 1.5);
        assert_eq!(fitting(2.25, window, (1280.0, 675.0)), 1.5);
        assert_eq!(fitting(2.0, window, (600.0, 400.0)), 1.0);
    }

    #[test]
    fn the_preview_gets_room_where_the_screen_has_it() {
        let width = |room| window_size((640.0, 450.0), LogicalSize::new(room, 700.0)).width;
        assert_eq!(width(1920.0), 640.0);
        WIDE.store(true, Ordering::Relaxed);
        assert_eq!(width(1920.0), 860.0);
        assert_eq!(width(800.0), 640.0);
        WIDE.store(false, Ordering::Relaxed);
    }

    #[test]
    fn a_window_of_another_scale_is_noticed() {
        let window = LogicalSize::new(640.0, 450.0);
        assert!(same_size(window.to_physical(1.25), (800, 562).into()));
        assert!(!same_size(window.to_physical(1.25), (640, 450).into()));
        assert!(!same_size(window.to_physical(1.0), (800, 563).into()));
    }
}
