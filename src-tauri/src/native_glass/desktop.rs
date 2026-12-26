//! The picture behind the glass on Windows 10.
//!
//! Windows.Graphics.Capture puts a yellow frame around the screen there, which
//! only Windows 11 lets a program turn off. The older ways to read the screen
//! have no such frame, and leave the launcher out of the picture just as well:
//!
//! * Desktop Duplication hands out each new picture of a monitor as a texture
//!   on our device, with the parts that changed.
//! * It does not always work: not for a monitor that stands on its side (the
//!   picture comes lying), not on a laptop where the program runs on the other
//!   GPU, and not while four other programs use it. Then GDI reads the part
//!   behind the window at every refresh, until Desktop Duplication works.

use super::*;
use std::time::{Duration, Instant};
use windows::Foundation::Metadata::ApiInformation;
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_MODE_ROTATION_IDENTITY, DXGI_MODE_ROTATION_UNSPECIFIED,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGIOutput1, IDXGIOutputDuplication, DXGI_ERROR_UNSUPPORTED, DXGI_ERROR_WAIT_TIMEOUT,
    DXGI_OUTDUPL_FRAME_INFO, DXGI_OUTDUPL_MOVE_RECT,
};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC,
    SelectObject, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, HBITMAP, HDC, SRCCOPY,
};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

/// Whether this Windows can capture the screen without the yellow frame.
pub(super) fn frame_can_be_hidden() -> bool {
    static CAN: OnceLock<bool> = OnceLock::new();
    *CAN.get_or_init(|| {
        ApiInformation::IsPropertyPresent(
            windows::core::h!("Windows.Graphics.Capture.GraphicsCaptureSession"),
            windows::core::h!("IsBorderRequired"),
        )
        .unwrap_or(true)
    })
}

/// The thread of the session before: a program may duplicate a monitor only
/// once at a time.
static LAST: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);

/// Feeds the glass from its own thread until `epoch` is over.
pub(super) fn start(
    n: &'static Native,
    device: ID3D11Device,
    epoch: u64,
) -> windows::core::Result<()> {
    let mut last = lock(&LAST);
    let before = last.take();
    *last = Some(
        std::thread::Builder::new()
            .name("glass-desktop".into())
            .spawn(move || {
                if let Some(before) = before {
                    let _ = before.join();
                }
                Feed { n, device, epoch }.run();
            })?,
    );
    Ok(())
}

struct Feed {
    n: &'static Native,
    device: ID3D11Device,
    epoch: u64,
}

/// A monitor, as it is until the next change of the displays.
struct Screen {
    monitor: HMONITOR,
    area: RECT,
    refresh: i64,
}

impl Screen {
    /// The one the window is on.
    fn of(hwnd: HWND) -> Self {
        let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        unsafe {
            let _ = GetMonitorInfoW(monitor, &mut info);
        }
        Screen {
            monitor,
            area: info.rcMonitor,
            refresh: refresh_period(monitor),
        }
    }
}

// DuplicateOutput can succeed yet deliver only timeouts or pointer updates.
// After the first desktop picture, even hours of silence are normal.
const FIRST_PICTURE: Duration = Duration::from_millis(250);

fn waiting_too_long(started: Option<Instant>, now: Instant) -> bool {
    started.is_some_and(|since| now.duration_since(since) >= FIRST_PICTURE)
}

impl Feed {
    fn over(&self) -> bool {
        self.n.epoch.load(Ordering::Acquire) != self.epoch
    }

    fn run(&self) {
        let mut told = false;
        while !self.over() {
            // It ends when the resolution changes or a game takes the screen,
            // and works again a moment later.
            let Err(e) = self.duplicate(&Screen::of(self.n.hwnd)) else {
                return;
            };
            if lock(&self.n.gpu).as_ref().is_some_and(|g| !g.alive()) {
                return signal_lost(self.n);
            }
            if !std::mem::replace(&mut told, true) {
                eprintln!("[FromZero] Native glass: reading the screen with GDI for now ({e})");
            }
            if let Err(e) = self.read_with_gdi(&Screen::of(self.n.hwnd), Duration::from_secs(1)) {
                eprintln!("[FromZero] Native glass: the screen cannot be read: {e}");
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }

    /// Shows each new picture; Ok once the session is over.
    fn duplicate(&self, screen: &Screen) -> windows::core::Result<()> {
        let duplication =
            unsafe { output_of(&self.device, screen.monitor)?.DuplicateOutput(&self.device)? };
        // What is on the screen already may only come with its next change:
        // our own layer brings one.
        redraw();
        let mut waiting = Some(Instant::now());
        let mut rects = Vec::new();
        let mut round = Instant::now();
        while !self.over() {
            if waiting_too_long(waiting, Instant::now()) {
                // Return to run() for GDI and a later retry, with no frame held.
                return Err(DXGI_ERROR_WAIT_TIMEOUT.into());
            }
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut picture = None;
            // Never wait in there: nothing can be drawn meanwhile, since it
            // holds on to the device.
            match unsafe { duplication.AcquireNextFrame(0, &mut info, &mut picture) } {
                Ok(()) => {}
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => {
                    next_refresh(&mut round);
                    continue;
                }
                Err(e) => return Err(e),
            }
            // Zero: only the mouse pointer moved.
            let picture = picture.filter(|_| info.LastPresentTime != 0);
            let shown = picture.map_or(Ok(()), |picture| {
                waiting = None;
                let known = unsafe { changed_parts(&duplication, &info, &mut rects) }.is_ok();
                self.show(
                    &picture.cast()?,
                    (screen.area.left, screen.area.top),
                    (
                        screen.area.right - screen.area.left,
                        screen.area.bottom - screen.area.top,
                    ),
                    (in_100_ns(info.LastPresentTime), screen.refresh),
                    known.then_some(rects.as_slice()),
                    || {
                        let _ = unsafe { duplication.ReleaseFrame() };
                    },
                )
            });
            // Already released if it was shown.
            let _ = unsafe { duplication.ReleaseFrame() };
            shown?;
        }
        Ok(())
    }

    /// Reads what is behind the window at every refresh, for `time`.
    fn read_with_gdi(&self, screen: &Screen, time: Duration) -> windows::core::Result<()> {
        let until = Instant::now() + time;
        let mut reader: Option<GdiReader> = None;
        let mut before = ((0, 0), Vec::new());
        let mut round = Instant::now();
        while !self.over() && Instant::now() < until {
            let Some(part) = part_behind(self.n.hwnd, screen.area) else {
                std::thread::sleep(Duration::from_millis(50));
                continue;
            };
            let size = (part.right - part.left, part.bottom - part.top);
            if reader.as_ref().map(|r| r.size) != Some(size) {
                reader = Some(GdiReader::new(&self.device, size)?);
            }
            if let Some(reader) = reader.as_ref() {
                let mut now = 0;
                unsafe { QueryPerformanceCounter(&mut now)? };
                let origin = (part.left, part.top);
                let pixels = reader.read(origin)?;
                // Most of the time nothing moves behind the window.
                if before.0 != origin || before.1 != pixels {
                    before = (origin, pixels.to_vec());
                    match lock(&self.n.gpu).as_ref() {
                        Some(gpu) => unsafe {
                            gpu.context.UpdateSubresource(
                                &reader.texture,
                                0,
                                None,
                                pixels.as_ptr().cast(),
                                size.0 as u32 * 4,
                                0,
                            );
                        },
                        None => return Ok(()),
                    }
                    let time = (in_100_ns(now), screen.refresh);
                    self.show(&reader.texture, origin, size, time, None, || ())?;
                }
            }
            next_refresh(&mut round);
        }
        Ok(())
    }

    /// Like a frame of Windows.Graphics.Capture (`on_frame`).
    fn show(
        &self,
        picture: &ID3D11Texture2D,
        origin: (i32, i32),
        size: (i32, i32),
        (time, refresh): (i64, i64),
        changed: Option<&[RECT]>,
        release: impl FnOnce(),
    ) -> windows::core::Result<()> {
        let frame = Frame {
            picture,
            size,
            origin,
            time,
            refresh,
            // Not known here: every picture is compared with the one before.
            tells_own: false,
        };
        show_frame(self.n, self.epoch, frame, changed, release)
    }
}

/// Waits until Windows has put a new picture together, or could have. `round`
/// is when it last did: with the display off it does not wait at all.
fn next_refresh(round: &mut Instant) {
    const SHORTEST: Duration = Duration::from_millis(2);
    let waited = unsafe { DwmFlush() }.is_ok() && round.elapsed() >= SHORTEST;
    if !waited {
        std::thread::sleep(Duration::from_millis(15));
    }
    *round = Instant::now();
}

/// The output of `device`'s adapter that shows `monitor`.
unsafe fn output_of(
    device: &ID3D11Device,
    monitor: HMONITOR,
) -> windows::core::Result<IDXGIOutput1> {
    let adapter = device.cast::<IDXGIDevice>()?.GetAdapter()?;
    let mut i = 0;
    loop {
        // Fails behind the last one.
        let output = adapter.EnumOutputs(i)?;
        let desc = output.GetDesc()?;
        if desc.Monitor == monitor {
            let upright = [DXGI_MODE_ROTATION_IDENTITY, DXGI_MODE_ROTATION_UNSPECIFIED];
            if !upright.contains(&desc.Rotation) {
                return Err(DXGI_ERROR_UNSUPPORTED.into());
            }
            return output.cast();
        }
        i += 1;
    }
}

/// Fills `rects` with where the picture differs from the one before, in the
/// monitor's coordinates.
unsafe fn changed_parts(
    duplication: &IDXGIOutputDuplication,
    info: &DXGI_OUTDUPL_FRAME_INFO,
    rects: &mut Vec<RECT>,
) -> windows::core::Result<()> {
    rects.clear();
    let room = info.TotalMetadataBufferSize;
    let mut used = 0;
    let mut moved = vec![
        DXGI_OUTDUPL_MOVE_RECT::default();
        room as usize / size_of::<DXGI_OUTDUPL_MOVE_RECT>()
    ];
    duplication.GetFrameMoveRects(room, moved.as_mut_ptr(), &mut used)?;
    moved.truncate(used as usize / size_of::<DXGI_OUTDUPL_MOVE_RECT>());
    let mut dirty = vec![RECT::default(); room as usize / size_of::<RECT>()];
    duplication.GetFrameDirtyRects(room, dirty.as_mut_ptr(), &mut used)?;
    dirty.truncate(used as usize / size_of::<RECT>());
    rects.extend(moved.iter().map(|m| m.DestinationRect));
    rects.append(&mut dirty);
    Ok(())
}

/// The part of the screen that the glass reads: the window and MARGIN around.
fn part_behind(hwnd: HWND, screen: RECT) -> Option<RECT> {
    let (x, y, w, h) = client_rect_screen(hwnd)?;
    let part = RECT {
        left: (x - MARGIN).max(screen.left),
        top: (y - MARGIN).max(screen.top),
        right: (x + w as i32 + MARGIN).min(screen.right),
        bottom: (y + h as i32 + MARGIN).min(screen.bottom),
    };
    (part.left < part.right && part.top < part.bottom).then_some(part)
}

/// Performance counter ticks, in the unit of the capture's times.
fn in_100_ns(ticks: i64) -> i64 {
    static PER_SECOND: OnceLock<i64> = OnceLock::new();
    let per_second = *PER_SECOND.get_or_init(|| {
        let mut frequency = 0;
        let _ = unsafe { QueryPerformanceFrequency(&mut frequency) };
        frequency.max(1)
    });
    (i128::from(ticks) * 10_000_000 / i128::from(per_second)) as i64
}

struct GdiReader {
    size: (i32, i32),
    texture: ID3D11Texture2D,
    memory: HDC,
    bitmap: HBITMAP,
    pixels: *mut u8,
}

impl GdiReader {
    fn new(device: &ID3D11Device, size: (i32, i32)) -> windows::core::Result<Self> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size.0 as u32,
            Height: size.1 as u32,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size.0,
                // From the top.
                biHeight: -size.1,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut texture = None;
        let mut pixels = std::ptr::null_mut();
        unsafe {
            device.CreateTexture2D(&desc, None, Some(&mut texture))?;
            let texture = texture.ok_or(windows::Win32::Foundation::E_FAIL)?;
            let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut pixels, None, 0)?;
            let memory = CreateCompatibleDC(None);
            SelectObject(memory, bitmap.into());
            Ok(GdiReader {
                size,
                texture,
                memory,
                bitmap,
                pixels: pixels.cast(),
            })
        }
    }

    /// The pixels of the screen from `at` on, row by row.
    fn read(&self, at: (i32, i32)) -> windows::core::Result<&[u8]> {
        let (w, h) = self.size;
        // SAFETY: the bitmap has w * h pixels of four bytes and lives as long
        // as `self`; BitBlt is done writing when it returns (one that reads
        // the screen is not batched).
        unsafe {
            let screen = GetDC(None);
            let done = BitBlt(self.memory, 0, 0, w, h, Some(screen), at.0, at.1, SRCCOPY);
            ReleaseDC(None, screen);
            done?;
            Ok(std::slice::from_raw_parts(
                self.pixels,
                (w * h * 4) as usize,
            ))
        }
    }
}

impl Drop for GdiReader {
    fn drop(&mut self) {
        // SAFETY: both were made in `new`; a deleted DC holds no bitmap.
        unsafe {
            let _ = DeleteDC(self.memory);
            let _ = DeleteObject(self.bitmap.into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::w;
    use windows::Win32::Foundation::COLORREF;
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_CPU_ACCESS_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_USAGE_STAGING,
    };
    use windows::Win32::Graphics::Gdi::{CreateSolidBrush, FillRect};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
    };

    #[test]
    fn only_the_first_desktop_picture_has_a_deadline() {
        let start = Instant::now();
        assert!(!waiting_too_long(Some(start), start));
        assert!(waiting_too_long(Some(start), start + FIRST_PICTURE));
        assert!(!waiting_too_long(None, start + Duration::from_secs(3600)));
    }

    struct TestWindow(HWND);

    impl TestWindow {
        fn new(left: i32, top: i32, width: i32, height: i32) -> Self {
            let style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
            let shown = WS_POPUP | WS_VISIBLE;
            let window = unsafe {
                CreateWindowExW(
                    style,
                    w!("Static"),
                    w!(""),
                    shown,
                    left,
                    top,
                    width,
                    height,
                    None,
                    None,
                    None,
                    None,
                )
            };
            TestWindow(window.unwrap())
        }

        fn fill(&self, colour: u32) {
            let mut area = RECT::default();
            unsafe {
                GetClientRect(self.0, &mut area).unwrap();
                let screen = GetDC(Some(self.0));
                let brush = CreateSolidBrush(COLORREF(colour));
                FillRect(screen, &area, brush);
                let _ = DeleteObject(brush.into());
                ReleaseDC(Some(self.0), screen);
            }
        }
    }

    impl Drop for TestWindow {
        fn drop(&mut self) {
            let _ = unsafe { DestroyWindow(self.0) };
        }
    }

    /// Blue, green and red at a place of the monitor's next picture.
    unsafe fn duplicated(
        duplication: &IDXGIOutputDuplication,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        at: (usize, usize),
    ) -> windows::core::Result<[u8; 3]> {
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut picture = None;
        duplication.AcquireNextFrame(100, &mut info, &mut picture)?;
        let picture: ID3D11Texture2D = picture.unwrap().cast()?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        picture.GetDesc(&mut desc);
        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.MiscFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        let mut copy = None;
        device.CreateTexture2D(&desc, None, Some(&mut copy))?;
        let copy = copy.unwrap();
        context.CopyResource(&copy, &picture);
        duplication.ReleaseFrame()?;
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        context.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        let start = at.1 * mapped.RowPitch as usize + at.0 * 4;
        let pixel = std::slice::from_raw_parts(mapped.pData.cast::<u8>().add(start), 3);
        let pixel = [pixel[0], pixel[1], pixel[2]];
        context.Unmap(&copy, 0);
        Ok(pixel)
    }

    /// Windows 11 runs this test, too: both ways of Windows 10 work there,
    /// except Desktop Duplication on a laptop whose screen is driven by the
    /// other GPU (DXGI_ERROR_UNSUPPORTED). GDI alone is checked there.
    #[test]
    fn both_ways_show_what_is_behind_the_launcher_and_not_the_launcher() {
        use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTOPRIMARY};
        const RED: u32 = 0x0000ff;
        let behind = TestWindow::new(100, 100, 400, 300);
        let launcher = TestWindow::new(200, 150, 200, 200);
        unsafe { SetWindowDisplayAffinity(launcher.0, WDA_EXCLUDEFROMCAPTURE).unwrap() };
        launcher.fill(RED);

        let monitor = unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) };
        let factory = unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }.unwrap();
        let adapter = unsafe { adapter_for_monitor(&factory, monitor) };
        let (device, context) = create_device(adapter.as_ref()).unwrap();
        let output = unsafe { output_of(&device, monitor) }.unwrap();
        let duplication = match unsafe { output.DuplicateOutput(&device) } {
            Ok(duplication) => Some(duplication),
            Err(e) if e.code() == DXGI_ERROR_UNSUPPORTED => None,
            Err(e) => panic!("Desktop Duplication: {e}"),
        };
        let gdi = GdiReader::new(&device, (20, 20)).unwrap();
        // It changes, and both follow: 0xBBGGRR here, blue first there.
        for (colour, wanted) in [(0x00a000, [0, 0xa0, 0]), (0xb04020, [0xb0, 0x40, 0x20])] {
            let deadline = Instant::now() + Duration::from_secs(10);
            let (mut one, mut other) = ([0; 3], [0; 3]);
            if duplication.is_none() {
                one = wanted;
            }
            while (one, other) != (wanted, wanted) {
                assert!(
                    Instant::now() < deadline,
                    "{one:?} and {other:?}, not {wanted:?}"
                );
                behind.fill(colour);
                launcher.fill(RED);
                if let Some(duplication) = duplication.as_ref() {
                    let pixel = unsafe { duplicated(duplication, &device, &context, (300, 250)) };
                    one = pixel.unwrap_or(one);
                }
                other.copy_from_slice(&gdi.read((290, 240)).unwrap()[..3]);
            }
        }
    }
}
