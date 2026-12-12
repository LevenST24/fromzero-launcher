//! Zero-copy frame transport from the WGC capture thread to the webview.
//!
//! The old path pulled every captured frame through the `bgframe://` custom
//! protocol: the capture thread copied the frame into a `Vec`, the protocol
//! handler cloned it again on the UI thread, WebView2 marshalled the multi-MB
//! body across processes, JS copied it into an `ArrayBuffer`, and only then
//! was it uploaded to WebGL. That request/response round-trip (plus a
//! `setTimeout` + `requestAnimationFrame` hop) is what made the glass lag
//! behind the content scrolling underneath it.
//!
//! WebView2 can share a block of memory directly with the page
//! (`ICoreWebView2SharedBuffer`). The capture thread writes pixels straight
//! into that block and the page reads them on its next vsync, with no IPC and
//! no extra copies.
//!
//! Memory layout (all words little-endian `u32`):
//!
//! ```text
//! [0]   MAGIC
//! [1]   index of the most recently published slot (NO_SLOT = none yet)
//! [2]   publish counter (bumped after every frame; JS compares it per vsync)
//! [3]   bytes per slot
//! [4 + i*4 ..] slot i: width, height, frame seq, reserved
//! HEADER_BYTES.. : SLOTS consecutive RGBA8 frames, each `slot_bytes` long
//! ```
//!
//! Three slots form a ring: the writer always fills the slot after the
//! published one, so the slot the page is reading is never overwritten until
//! two newer frames have been published (>= 2 capture intervals).

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::RwLock;

pub const HEADER_BYTES: usize = 64;
pub const SLOTS: usize = 3;
pub const MAGIC: u32 = 0x4C47_465A; // "ZFGL"
pub const NO_SLOT: u32 = u32::MAX;

struct Mapping {
    ptr: *mut u8,
    len: usize,
    slot_bytes: usize,
    id: u32,
}

// SAFETY: the pointer refers to a process-wide file mapping owned by a
// WebView2 shared buffer that is only released (on the UI thread) after the
// mapping has been removed from `MAPPING` under the write lock.
unsafe impl Send for Mapping {}
unsafe impl Sync for Mapping {}

static MAPPING: RwLock<Option<Mapping>> = RwLock::new(None);
/// Id of the buffer the page has confirmed it is listening to. Frames go to
/// the shared buffer only after this matches, so a page that never received
/// the buffer keeps working through the `bgframe://` fallback.
static ACKED_ID: AtomicU32 = AtomicU32::new(0);
static NEXT_ID: AtomicU32 = AtomicU32::new(1);
/// Allocation currently being created on the UI thread (avoids queuing the
/// same allocation twice while one is in flight).
static PENDING_BYTES: AtomicU64 = AtomicU64::new(0);

fn words(m: &Mapping) -> &[AtomicU32] {
    // SAFETY: the mapping is at least HEADER_BYTES long and page aligned.
    unsafe { std::slice::from_raw_parts(m.ptr as *const AtomicU32, HEADER_BYTES / 4) }
}

/// Called by the page once it holds the buffer with the given id.
pub fn acknowledge(id: u32) {
    ACKED_ID.store(id, Ordering::Release);
}

/// Writes one frame into the next ring slot and publishes it.
///
/// `fill` receives the destination slice (exactly `w * h * 4` bytes) and must
/// write tightly packed RGBA rows into it. Returns `false` (without calling
/// `fill`) when no acknowledged buffer large enough is available.
pub fn publish_with(w: u32, h: u32, seq: u64, fill: impl FnOnce(&mut [u8])) -> bool {
    let Ok(guard) = MAPPING.read() else {
        return false;
    };
    let Some(m) = guard.as_ref() else {
        return false;
    };
    if m.id != ACKED_ID.load(Ordering::Acquire) {
        return false;
    }
    let frame_bytes = w as usize * h as usize * 4;
    if frame_bytes == 0 || frame_bytes > m.slot_bytes {
        return false;
    }

    let hdr = words(m);
    let published = hdr[1].load(Ordering::Acquire);
    let slot = if published == NO_SLOT {
        0
    } else {
        (published as usize + 1) % SLOTS
    };
    let offset = HEADER_BYTES + slot * m.slot_bytes;
    debug_assert!(offset + frame_bytes <= m.len);

    // SAFETY: offset + frame_bytes is within the mapping (checked against
    // slot_bytes above), and only this capture thread ever writes pixel data.
    let dst = unsafe { std::slice::from_raw_parts_mut(m.ptr.add(offset), frame_bytes) };
    fill(dst);

    let base = 4 + slot * 4;
    hdr[base].store(w, Ordering::Relaxed);
    hdr[base + 1].store(h, Ordering::Relaxed);
    hdr[base + 2].store(seq as u32, Ordering::Relaxed);
    // Release: pixel + slot metadata writes become visible before the page
    // can observe the new published slot / counter.
    hdr[1].store(slot as u32, Ordering::Release);
    hdr[2].fetch_add(1, Ordering::AcqRel);
    true
}

/// Mark the buffer as empty and wipe pixel data. Called when capture stops so
/// that a stale desktop image is never shown on the next summon and the
/// desktop contents do not linger in shared memory while hidden.
pub fn clear() {
    let Ok(guard) = MAPPING.write() else {
        return;
    };
    if let Some(m) = guard.as_ref() {
        words(m)[1].store(NO_SLOT, Ordering::Release);
        // SAFETY: the write lock excludes the capture thread from writing.
        unsafe {
            std::ptr::write_bytes(m.ptr.add(HEADER_BYTES), 0, m.len - HEADER_BYTES);
        }
        words(m)[2].fetch_add(1, Ordering::AcqRel);
    }
}

fn current_slot_bytes() -> usize {
    MAPPING
        .read()
        .ok()
        .and_then(|g| g.as_ref().map(|m| m.slot_bytes))
        .unwrap_or(0)
}

/// Set once the page has registered its `sharedbufferreceived` listener.
/// WebView2 drops a buffer posted before that (the window is shown, and the
/// capture pre-warmed, while the page is still loading), so nothing is posted
/// until the page asks for it.
static PAGE_READY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Make sure a shared buffer big enough for `w x h` RGBA frames exists and has
/// been posted to the page. Allocation runs asynchronously on the UI thread;
/// frames keep flowing through the fallback path until the page acknowledges.
#[cfg(target_os = "windows")]
pub fn ensure_for_window(window: &tauri::WebviewWindow, w: u32, h: u32) {
    if PAGE_READY.load(Ordering::Acquire) {
        post_buffer(window, w, h, false);
    }
}

/// The page is listening: (re)post a buffer even if one exists already, since
/// a page that just (re)loaded holds no view of it.
#[cfg(target_os = "windows")]
pub fn page_ready(window: &tauri::WebviewWindow, w: u32, h: u32) {
    PAGE_READY.store(true, Ordering::Release);
    post_buffer(window, w, h, true);
}

#[cfg(target_os = "windows")]
fn post_buffer(window: &tauri::WebviewWindow, w: u32, h: u32, force: bool) {
    let needed = w as usize * h as usize * 4;
    if needed == 0 || (!force && needed <= current_slot_bytes()) {
        return;
    }
    // Round up to 256 KiB so small DPI/size jitter does not reallocate.
    let slot_bytes = needed.div_ceil(256 * 1024) * 256 * 1024;
    if !force && PENDING_BYTES.swap(slot_bytes as u64, Ordering::AcqRel) == slot_bytes as u64 {
        return;
    }
    let result = window.with_webview(move |webview| {
        if let Err(e) = create_and_post(&webview, slot_bytes, force) {
            eprintln!("[FromZero] Shared frame buffer unavailable, using fallback: {e}");
        }
        PENDING_BYTES.store(0, Ordering::Release);
    });
    if let Err(e) = result {
        PENDING_BYTES.store(0, Ordering::Release);
        eprintln!("[FromZero] with_webview failed: {e}");
    }
}

#[cfg(target_os = "windows")]
thread_local! {
    // COM objects stay on the UI thread that created them.
    static UI_BUFFER: std::cell::RefCell<
        Option<webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2SharedBuffer>,
    > = const { std::cell::RefCell::new(None) };
}

#[cfg(target_os = "windows")]
fn create_and_post(
    webview: &tauri::webview::PlatformWebview,
    slot_bytes: usize,
    force: bool,
) -> Result<(), String> {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2Environment12, ICoreWebView2_17, COREWEBVIEW2_SHARED_BUFFER_ACCESS_READ_ONLY,
    };
    use windows::core::{Interface, PCWSTR};

    if !force && slot_bytes <= current_slot_bytes() {
        return Ok(());
    }
    let total = HEADER_BYTES + SLOTS * slot_bytes;

    unsafe {
        let env12: ICoreWebView2Environment12 = webview
            .environment()
            .cast()
            .map_err(|e| format!("WebView2 runtime too old for shared buffers: {e}"))?;
        let core17: ICoreWebView2_17 = webview
            .controller()
            .CoreWebView2()
            .and_then(|c| c.cast())
            .map_err(|e| format!("ICoreWebView2_17 unavailable: {e}"))?;

        let buffer = env12
            .CreateSharedBuffer(total as u64)
            .map_err(|e| format!("CreateSharedBuffer failed: {e}"))?;
        let mut ptr: *mut u8 = std::ptr::null_mut();
        buffer
            .Buffer(&mut ptr)
            .map_err(|e| format!("SharedBuffer::Buffer failed: {e}"))?;
        if ptr.is_null() {
            return Err("shared buffer pointer is null".into());
        }

        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let mapping = Mapping {
            ptr,
            len: total,
            slot_bytes,
            id,
        };
        {
            let hdr = words(&mapping);
            hdr[0].store(MAGIC, Ordering::Relaxed);
            hdr[1].store(NO_SLOT, Ordering::Relaxed);
            hdr[2].store(0, Ordering::Relaxed);
            hdr[3].store(slot_bytes as u32, Ordering::Release);
        }

        // Swap in the new mapping before posting it; the capture thread keeps
        // using the fallback path until the page acknowledges the new id.
        MAPPING
            .write()
            .map_err(|_| "shared frame lock poisoned".to_string())?
            .replace(mapping);

        let meta = format!(
            "{{\"kind\":\"fromzero-glass-frames\",\"id\":{id},\"slotBytes\":{slot_bytes},\"slots\":{SLOTS},\"headerBytes\":{HEADER_BYTES}}}"
        );
        let meta_w: Vec<u16> = meta.encode_utf16().chain(Some(0)).collect();
        core17
            .PostSharedBufferToScript(
                &buffer,
                COREWEBVIEW2_SHARED_BUFFER_ACCESS_READ_ONLY,
                PCWSTR(meta_w.as_ptr()),
            )
            .map_err(|e| format!("PostSharedBufferToScript failed: {e}"))?;

        // The previous buffer is no longer referenced by the capture thread
        // (mapping swapped under the write lock); release it here on the UI
        // thread. The page releases its own view when the new one arrives.
        let old = UI_BUFFER.with(|cell| cell.borrow_mut().replace(buffer));
        if let Some(old) = old {
            let _ = old.Close();
        }
    }
    Ok(())
}
