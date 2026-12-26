//! Tells the page once per summon whether what is behind the window is dark or
//! light, for the theme that follows it.
//!
//! The first captured frame comes 20 to 550 ms after the window shows, and
//! nothing is known before it: the page starts with the last answer, and
//! changes over if this one differs.

use super::*;
use tauri::Emitter;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Resource, D3D11_CPU_ACCESS_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_FLAG_DO_NOT_WAIT,
    D3D11_MAP_READ, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::DXGI_ERROR_WAS_STILL_DRAWING;

/// Sent to the page, with an `Answer`.
const EVENT: &str = "glass-backdrop";

/// A frame later than this after the summon gets no answer: the page would
/// change under the user's eyes.
const IN_TIME: std::time::Duration = std::time::Duration::from_millis(600);

/// The linear light at which dark and light text read about equally well on
/// the glass, which dims or lifts what is behind by itself; and how far past
/// it a backdrop must go to change the last answer.
const MIDDLE: f32 = 0.30;
const MARGIN: f32 = 0.05;

#[derive(Clone, Copy, serde::Serialize)]
struct Answer {
    dark: bool,
}

/// The summon that waits for its answer.
static ASKED: Mutex<Option<(std::time::Instant, tauri::WebviewWindow)>> = Mutex::new(None);
/// The last answer.
static DARK: Mutex<Option<bool>> = Mutex::new(None);

/// The hidden window is about to show.
pub fn summoned(window: &tauri::WebviewWindow) {
    *lock(&ASKED) = Some((std::time::Instant::now(), window.clone()));
}

/// The glass was drawn with a new frame: the first one since the summon gives
/// the answer. The GPU can take long to get to it (woken a moment ago, or busy
/// with a game), so a thread waits for it, not the one that draws.
pub(super) fn drawn(n: &'static Native, gpu: &Gpu) {
    // A draw that was put off left the levels of the last summon.
    if gpu.first_drawn.is_none() {
        return;
    }
    let Some((at, window)) = lock(&ASKED).take() else {
        return;
    };
    if at.elapsed() > IN_TIME {
        return;
    }
    let Some(copy) = gpu.copy_levels() else {
        return;
    };
    std::thread::spawn(move || {
        while at.elapsed() < IN_TIME {
            std::thread::sleep(std::time::Duration::from_millis(1));
            let read = match lock(&n.gpu).as_ref() {
                Some(gpu) => gpu.read_levels(&copy),
                None => return,
            };
            match read {
                Ok(Some(levels)) => return tell(&window, levels, at),
                Ok(None) => {}
                Err(_) => return,
            }
        }
    });
}

fn tell(window: &tauri::WebviewWindow, levels: [u8; 4], summoned: std::time::Instant) {
    let dark = {
        let mut last = lock(&DARK);
        let dark = is_dark(levels, *last);
        *last = Some(dark);
        dark
    };
    let kind = if dark { "dark" } else { "light" };
    let ms = summoned.elapsed().as_millis();
    eprintln!("[FromZero] Behind the launcher it is {kind} (known after {ms} ms)");
    let _ = window.emit(EVENT, Answer { dark });
}

/// Whether a backdrop with these levels (PSTone's output) calls for the dark
/// theme, given the last answer.
fn is_dark([bright, dark, red, blue]: [u8; 4], last: Option<bool>) -> bool {
    // The colour between the levels, in the backdrop's hue.
    let level = (f32::from(bright) + f32::from(dark)) / 510.0;
    let off = |v: u8| (f32::from(v) - 128.0) / 127.0;
    let (r, b) = (off(red), off(blue));
    let g = -(0.2126 * r + 0.0722 * b) / 0.7152;
    let linear = |v: f32| (level + v).clamp(0.0, 1.0).powf(2.2);
    let light = 0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b);
    let limit = match last {
        Some(true) => MIDDLE + MARGIN,
        Some(false) => MIDDLE - MARGIN,
        None => MIDDLE,
    };
    light < limit
}

/// A copy of the levels that the CPU can read, on the device that made it.
struct Copied {
    texture: ID3D11Resource,
    device: ID3D11Device,
}

impl Gpu {
    /// Queues a copy of the levels drawn last.
    fn copy_levels(&self) -> Option<Copied> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: 1,
            Height: 1,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        let mut copy = None;
        // SAFETY: plain calls on our own device and textures of equal size.
        unsafe {
            self.device
                .CreateTexture2D(&desc, None, Some(&mut copy))
                .ok()?;
            let texture: ID3D11Resource = copy?.cast().ok()?;
            let tone = self.tone.rtv.GetResource().ok()?;
            self.context.CopyResource(&texture, &tone);
            self.context.Flush();
            Some(Copied {
                texture,
                device: self.device.clone(),
            })
        }
    }

    /// The copied levels, or None while the GPU has not got to them.
    fn read_levels(&self, copy: &Copied) -> windows::core::Result<Option<[u8; 4]>> {
        // Rebuilt since: the copy is lost with the old device.
        if self.device != copy.device {
            return Err(windows::Win32::Foundation::E_FAIL.into());
        }
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        let flags = D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32;
        // SAFETY: the texture holds four bytes, read while mapped.
        unsafe {
            match self
                .context
                .Map(&copy.texture, 0, D3D11_MAP_READ, flags, Some(&mut mapped))
            {
                Err(e) if e.code() == DXGI_ERROR_WAS_STILL_DRAWING => return Ok(None),
                other => other?,
            }
            let levels = mapped.pData.cast::<[u8; 4]>().read_unaligned();
            self.context.Unmap(&copy.texture, 0);
            Ok(Some(levels))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// PSTone's output for an even colour.
    fn levels(r: f32, g: f32, b: f32) -> [u8; 4] {
        let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let byte = |v: f32| (v * 255.0).round() as u8;
        let hue = |v: f32| (128.0 + 127.0 * (v - luma)).round() as u8;
        [byte(luma), byte(luma), hue(r), hue(b)]
    }

    #[test]
    fn dark_and_light_backdrops() {
        for (r, g, b, dark) in [
            (0.0, 0.0, 0.0, true),
            (0.12, 0.12, 0.12, true),
            (0.23, 0.45, 0.94, true),
            (1.0, 0.0, 0.0, true),
            (1.0, 0.56, 0.3, false),
            (0.8, 0.94, 0.92, false),
            (1.0, 1.0, 1.0, false),
        ] {
            for last in [None, Some(true), Some(false)] {
                assert_eq!(is_dark(levels(r, g, b), last), dark, "{r} {g} {b} {last:?}");
            }
        }
    }

    #[test]
    fn a_backdrop_near_the_middle_keeps_the_last_answer() {
        let grey = MIDDLE.powf(1.0 / 2.2);
        for v in [grey - 0.02, grey, grey + 0.02] {
            assert!(is_dark(levels(v, v, v), Some(true)));
            assert!(!is_dark(levels(v, v, v), Some(false)));
        }
    }
}
