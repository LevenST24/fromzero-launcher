//! Tells the page once per summon whether what is behind the window is dark or
//! light, for the theme that follows it.
//!
//! The first captured frame comes 20 to 550 ms after the window shows, and
//! nothing is known before it: the page starts with the last answer, and
//! changes over if this one differs.

use super::*;
use tauri::Emitter;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Resource, D3D11_CPU_ACCESS_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ,
    D3D11_USAGE_STAGING,
};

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

/// The first new frame since the summon has been drawn: the answer from its
/// levels, and the window it is for. The caller sends it (`send`) once it has
/// let go of the GPU objects.
pub(super) fn answer(gpu: &Gpu) -> Option<(tauri::WebviewWindow, bool)> {
    let (at, window) = lock(&ASKED).take()?;
    if at.elapsed() > IN_TIME {
        return None;
    }
    let levels = gpu.tone_levels()?;
    let mut last = lock(&DARK);
    let dark = is_dark(levels, *last);
    *last = Some(dark);
    Some((window, dark))
}

pub(super) fn send((window, dark): (tauri::WebviewWindow, bool)) {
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

impl Gpu {
    /// The levels drawn last, read back; waits for the GPU (well under a
    /// millisecond, once per summon).
    fn tone_levels(&self) -> Option<[u8; 4]> {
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
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: `copy` is a 1x1 texture of four bytes, read while mapped.
        unsafe {
            self.device
                .CreateTexture2D(&desc, None, Some(&mut copy))
                .ok()?;
            let copy: ID3D11Resource = copy?.cast().ok()?;
            let tone = self.tone.rtv.GetResource().ok()?;
            self.context.CopyResource(&copy, &tone);
            self.context
                .Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .ok()?;
            let levels = mapped.pData.cast::<[u8; 4]>().read_unaligned();
            self.context.Unmap(&copy, 0);
            Some(levels)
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
