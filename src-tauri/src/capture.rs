use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device, ID3D11Texture2D, D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_MAPPED_SUBRESOURCE,
    D3D11_MAP_READ, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows_capture::{
    capture::{Context, GraphicsCaptureApiHandler},
    frame::Frame,
    graphics_capture_api::InternalCaptureControl,
    monitor::Monitor,
    settings::{
        ColorFormat, CursorCaptureSettings, DirtyRegionSettings, DrawBorderSettings,
        MinimumUpdateIntervalSettings, SecondaryWindowSettings, Settings,
    },
};

#[derive(Clone)]
pub struct FrameData {
    pub w: u32,
    pub h: u32,
    pub seq: u64,
    pub data: Arc<Vec<u8>>, // RGBA, no padding
}

// Latest captured frame (frontend pulls via custom protocol)
pub static LATEST_FRAME: Mutex<Option<FrameData>> = Mutex::new(None);
// Crop region: x0, y0, x1, y1 (in physical pixels relative to primary monitor)
pub static CROP: Mutex<(u32, u32, u32, u32)> = Mutex::new((0, 0, 1, 1));
// Global frame sequence counter
type CaptureCtrl = windows_capture::capture::CaptureControl<
    CaptureHandler,
    Box<dyn std::error::Error + Send + Sync>,
>;

static SEQ: AtomicU64 = AtomicU64::new(0);
// Incremented as soon as a stop is requested. Work queued before that point
// carries the old epoch and is refused even if it starts running later.
static LIFECYCLE_EPOCH: AtomicU64 = AtomicU64::new(1);
// Capture session control handle
static CONTROL: OnceLock<Mutex<Option<CaptureCtrl>>> = OnceLock::new();
// Global target capture FPS
pub static CAPTURE_FPS: AtomicU32 = AtomicU32::new(60);

fn control_slot() -> &'static Mutex<Option<CaptureCtrl>> {
    CONTROL.get_or_init(|| Mutex::new(None))
}

/// Persistent CPU-readable copy target. windows-capture's `buffer_crop`
/// allocates a new staging texture for every frame; reusing one avoids a
/// D3D11 allocation per frame on the capture thread.
struct Staging {
    texture: ID3D11Texture2D,
    w: u32,
    h: u32,
}

pub struct CaptureHandler {
    staging: Option<Staging>,
}

impl CaptureHandler {
    /// Copy the crop region of `frame` into a staging texture, map it, and hand
    /// the row-pitched pixels to `sink`.
    fn read_crop(
        &mut self,
        frame: &Frame,
        crop: (u32, u32, u32, u32),
        sink: impl FnOnce(&[u8], u32, u32, usize),
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let (x0, y0, x1, y1) = crop;
        let (fw, fh) = (frame.width(), frame.height());
        let x1 = x1.min(fw);
        let y1 = y1.min(fh);
        if x1 <= x0 || y1 <= y0 {
            return Ok(());
        }
        let (w, h) = (x1 - x0, y1 - y0);

        // SAFETY: the texture belongs to the live frame; device/context are
        // the ones windows-capture created it with.
        unsafe {
            let src = frame.as_raw_texture();
            let device: ID3D11Device = src.GetDevice()?;
            let context = device.GetImmediateContext()?;

            let reuse = matches!(&self.staging, Some(s) if s.w == w && s.h == h);
            if !reuse {
                let mut src_desc = D3D11_TEXTURE2D_DESC::default();
                src.GetDesc(&mut src_desc);
                let desc = D3D11_TEXTURE2D_DESC {
                    Width: w,
                    Height: h,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: src_desc.Format,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_STAGING,
                    BindFlags: 0,
                    CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                    MiscFlags: 0,
                };
                let mut tex = None;
                device.CreateTexture2D(&desc, None, Some(&mut tex))?;
                let texture = tex.ok_or("CreateTexture2D returned null")?;
                self.staging = Some(Staging { texture, w, h });
            }
            let staging = &self.staging.as_ref().ok_or("staging missing")?.texture;

            let region = D3D11_BOX {
                left: x0,
                top: y0,
                front: 0,
                right: x1,
                bottom: y1,
                back: 1,
            };
            context.CopySubresourceRegion(staging, 0, 0, 0, 0, src, 0, Some(&region));

            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            context.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let pitch = mapped.RowPitch as usize;
            let data = std::slice::from_raw_parts(mapped.pData as *const u8, pitch * h as usize);
            sink(data, w, h, pitch);
            context.Unmap(staging, 0);
        }
        Ok(())
    }
}

/// Copy `h` rows of `w` RGBA pixels from a pitched source into a packed slice.
fn copy_rows(dst: &mut [u8], src: &[u8], w: u32, h: u32, pitch: usize) {
    let row = w as usize * 4;
    if pitch == row {
        dst.copy_from_slice(&src[..row * h as usize]);
        return;
    }
    for (y, out) in dst.chunks_exact_mut(row).take(h as usize).enumerate() {
        out.copy_from_slice(&src[y * pitch..y * pitch + row]);
    }
}

impl GraphicsCaptureApiHandler for CaptureHandler {
    type Flags = ();
    type Error = Box<dyn std::error::Error + Send + Sync>;

    fn new(_ctx: Context<Self::Flags>) -> Result<Self, Self::Error> {
        Ok(Self { staging: None })
    }

    fn on_frame_arrived(
        &mut self,
        frame: &mut Frame,
        _control: InternalCaptureControl,
    ) -> Result<(), Self::Error> {
        let Ok(crop) = CROP.lock() else {
            return Ok(());
        };
        let crop = *crop;

        self.read_crop(frame, crop, |src, w, h, pitch| {
            let seq = SEQ.fetch_add(1, Ordering::Relaxed) + 1;

            // Fast path: write straight into the page-visible shared buffer.
            if crate::shared_frame::publish_with(w, h, seq, |dst| copy_rows(dst, src, w, h, pitch))
            {
                return;
            }

            // Fallback: keep the latest frame for the bgframe:// protocol.
            let Ok(mut slot) = LATEST_FRAME.lock() else {
                return;
            };
            // Reclaim the previous frame's buffer if nobody else holds it,
            // reusing its capacity instead of allocating per frame.
            let mut buf = slot
                .take()
                .and_then(|old| Arc::try_unwrap(old.data).ok())
                .unwrap_or_default();
            buf.resize(w as usize * h as usize * 4, 0);
            copy_rows(&mut buf, src, w, h, pitch);
            *slot = Some(FrameData {
                w,
                h,
                seq,
                data: Arc::new(buf),
            });
        })
    }

    fn on_closed(&mut self) -> Result<(), Self::Error> {
        // The control handle can outlive a session that the OS closed. Mark it
        // inactive so the next focus event creates a fresh session.
        SESSION_FPS.store(0, Ordering::Release);
        if let Ok(mut frame) = LATEST_FRAME.lock() {
            *frame = None;
        }
        Ok(())
    }
}

/// Check if capture session is active
pub fn is_active() -> bool {
    SESSION_FPS.load(Ordering::Acquire) != 0
        && control_slot()
            .lock()
            .map(|slot| slot.is_some())
            .unwrap_or(false)
}

/// FPS the current session was created with (0 = no session). Lets `start`
/// reuse a live session when only the crop region changed.
static SESSION_FPS: AtomicU32 = AtomicU32::new(0);
/// Serializes capture lifecycle changes. Pre-warm, frontend start and focus-loss
/// stop can otherwise race and leave a hidden window capturing the desktop.
static LIFECYCLE_LOCK: Mutex<()> = Mutex::new(());

pub fn lifecycle_epoch() -> u64 {
    LIFECYCLE_EPOCH.load(Ordering::Acquire)
}

fn stop_session() {
    let control = control_slot().lock().ok().and_then(|mut slot| slot.take());
    if let Some(control) = control {
        let _ = control.stop();
    }
    SESSION_FPS.store(0, Ordering::Release);
    if let Ok(mut frame) = LATEST_FRAME.lock() {
        *frame = None;
    }
    crate::shared_frame::clear();
}

/// The native renderer reads its own bounds. Only the WebGL fallback
/// needs a CPU crop and space in the page's shared frame buffer.
enum Target {
    #[cfg(target_os = "windows")]
    Native,
    WebGl {
        pos: tauri::PhysicalPosition<i32>,
        size: tauri::PhysicalSize<u32>,
        pad: u32,
    },
}

impl Target {
    fn for_window(window: &tauri::WebviewWindow) -> Result<Self, String> {
        #[cfg(target_os = "windows")]
        if crate::native_glass::is_ready() {
            return Ok(Self::Native);
        }
        let pos = window.outer_position().map_err(|e| e.to_string())?;
        let size = window.outer_size().map_err(|e| e.to_string())?;
        let pad = (40.0 * window.scale_factor().unwrap_or(1.0)).round() as u32;
        #[cfg(target_os = "windows")]
        crate::shared_frame::ensure_for_window(window, size.width + 2 * pad, size.height + 2 * pad);
        Ok(Self::WebGl { pos, size, pad })
    }
}

pub fn start_for_epoch(
    expected_epoch: u64,
    window: &tauri::WebviewWindow,
    #[cfg(target_os = "windows")] prepared: Option<crate::native_glass::Capture>,
) -> Result<bool, String> {
    // Tauri may need the UI thread for these queries. Never wait for it
    // under the lifecycle lock: a blur on that thread takes the same lock.
    let target = Target::for_window(window)?;
    #[cfg(target_os = "windows")]
    if matches!(target, Target::Native) && prepared.is_some() {
        // The WebView may still be handling focus. Only a prepared native
        // pool can start here. On contention or an inconclusive focus
        // check, fall through to the regular window queries below.
        if let Ok(_guard) = LIFECYCLE_LOCK.try_lock() {
            if expected_epoch != lifecycle_epoch() {
                return Ok(false);
            }
            if crate::native_glass::has_keyboard_focus() {
                crate::native_glass::start(prepared)?;
                return Ok(true);
            }
        }
    }
    if !window.is_visible().unwrap_or(false) || !window.is_focused().unwrap_or(false) {
        return Err("安全限制: 窗口不可见时无法启动后台捕获。".to_string());
    }
    let _lifecycle_guard = LIFECYCLE_LOCK
        .lock()
        .map_err(|_| "capture lifecycle mutex poisoned".to_string())?;
    if expected_epoch != lifecycle_epoch() {
        return Ok(false);
    }

    let (win_x, win_y, win_w, win_h, pad_phys) = match target {
        #[cfg(target_os = "windows")]
        Target::Native => {
            crate::native_glass::start(prepared)?;
            return Ok(true);
        }
        Target::WebGl { pos, size, pad } => (pos.x, pos.y, size.width, size.height, pad),
    };

    let monitor = Monitor::primary().map_err(|e| e.to_string())?;
    let mon_w = monitor.width().map_err(|e| e.to_string())?;
    let mon_h = monitor.height().map_err(|e| e.to_string())?;

    // Apply the physical padding to expand the capture bounding box outside the window
    let x0 = (win_x - pad_phys as i32).max(0) as u32;
    let y0 = (win_y - pad_phys as i32).max(0) as u32;
    let x1 = ((win_x + win_w as i32 + pad_phys as i32) as u32).min(mon_w);
    let y1 = ((win_y + win_h as i32 + pad_phys as i32) as u32).min(mon_h);

    if x1 <= x0 || y1 <= y0 {
        return Err("Invalid window capture bounds: window is off-screen".to_string());
    }

    *CROP.lock().map_err(|_| "CROP mutex poisoned".to_string())? = (x0, y0, x1, y1);

    let fps = CAPTURE_FPS.load(Ordering::Relaxed).max(1);
    if is_active() && SESSION_FPS.load(Ordering::Relaxed) == fps {
        // Live session with the right FPS: crop already updated, nothing to do.
        return Ok(true);
    }

    stop_session();

    // stop() invalidates the epoch before waiting for this lock, so check once
    // more after monitor setup and before creating the expensive WGC session.
    if expected_epoch != lifecycle_epoch() {
        return Ok(false);
    }

    let duration = std::time::Duration::from_nanos((1_000_000_000.0 / fps as f64).round() as u64);

    let settings = Settings::new(
        monitor,
        CursorCaptureSettings::WithoutCursor,
        DrawBorderSettings::WithoutBorder,
        SecondaryWindowSettings::Default,
        MinimumUpdateIntervalSettings::Custom(duration),
        DirtyRegionSettings::Default,
        ColorFormat::Rgba8,
        (),
    );

    let control = CaptureHandler::start_free_threaded(settings).map_err(|e| e.to_string())?;
    *control_slot()
        .lock()
        .map_err(|_| "control mutex poisoned".to_string())? = Some(control);
    SESSION_FPS.store(fps, Ordering::Release);
    Ok(true)
}

/// Terminate the capture session.
pub fn stop() {
    LIFECYCLE_EPOCH.fetch_add(1, Ordering::AcqRel);
    // Recover a poisoned lifecycle lock here: stopping capture is a privacy
    // boundary and should remain best-effort even after another thread panics.
    let _lifecycle_guard = LIFECYCLE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    #[cfg(target_os = "windows")]
    crate::native_glass::stop();
    stop_session();
}
