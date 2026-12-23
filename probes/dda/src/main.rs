use std::time::{Duration, Instant};
use windows::core::*;
use windows::Graphics::Capture::*;
use windows::Graphics::DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::WinRT::{Direct3D11::*, Graphics::Capture::*, *};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::WindowsAndMessaging::*;

mod shown;
unsafe extern "system" fn wnd(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    DefWindowProcW(h, m, w, l)
}
unsafe fn window(x: i32, y: i32, w: i32, h: i32) -> HWND {
    let c = WNDCLASSW { lpfnWndProc: Some(wnd), lpszClassName: w!("ddaprobe"), ..Default::default() };
    RegisterClassW(&c);
    CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, w!("ddaprobe"), w!(""), WS_POPUP | WS_VISIBLE, x, y, w, h, None, None, None, None).unwrap()
}
unsafe fn pump() {
    let mut m = MSG::default();
    while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() { DispatchMessageW(&m); }
}
unsafe fn fill(h: HWND, c: u32) {
    let dc = GetDC(Some(h));
    let b = CreateSolidBrush(COLORREF(c));
    let mut r = RECT::default();
    let _ = GetClientRect(h, &mut r);
    FillRect(dc, &r, b);
    let _ = DeleteObject(b.into());
    ReleaseDC(Some(h), dc);
    let _ = GdiFlush();
}
fn sleep(ms: u64) { let t = Instant::now(); while t.elapsed() < Duration::from_millis(ms) { unsafe { pump() }; std::thread::sleep(Duration::from_millis(5)); } }

struct Cap { dev: ID3D11Device, ctx: ID3D11DeviceContext, out: IDXGIOutput1, dup: Option<IDXGIOutputDuplication>, shot: Option<ID3D11Texture2D> }
impl Cap {
    unsafe fn next(&mut self, ms: u32) -> Result<DXGI_OUTDUPL_FRAME_INFO> {
        let dup = self.dup.as_ref().unwrap();
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut res = None;
        dup.AcquireNextFrame(ms, &mut info, &mut res)?;
        let tex: ID3D11Texture2D = res.unwrap().cast()?;
        let mut d = D3D11_TEXTURE2D_DESC::default();
        tex.GetDesc(&mut d);
        d.Usage = D3D11_USAGE_STAGING; d.BindFlags = 0; d.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32; d.MiscFlags = 0;
        let mut s = None;
        self.dev.CreateTexture2D(&d, None, Some(&mut s))?;
        let s = s.unwrap();
        self.ctx.CopyResource(&s, &tex);
        self.shot = Some(s);
        dup.ReleaseFrame()?;
        Ok(info)
    }
    unsafe fn drain(&mut self) { while self.next(60).is_ok() {} }
    /// r,g,b at a place of the last picture.
    unsafe fn px(&self, x: usize, y: usize) -> [u8; 3] {
        let s = self.shot.as_ref().unwrap();
        let mut m = D3D11_MAPPED_SUBRESOURCE::default();
        self.ctx.Map(s, 0, D3D11_MAP_READ, 0, Some(&mut m)).unwrap();
        let p = (m.pData as *const u8).add(y * m.RowPitch as usize + x * 4);
        let v = [*p.add(2), *p.add(1), *p];
        self.ctx.Unmap(s, 0);
        v
    }
}
unsafe fn device(a: &IDXGIAdapter1) -> (ID3D11Device, ID3D11DeviceContext) {
    let (mut d, mut c) = (None, None);
    D3D11CreateDevice(a, D3D_DRIVER_TYPE_UNKNOWN, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut d), None, Some(&mut c)).unwrap();
    (d.unwrap(), c.unwrap())
}
unsafe fn wgc(dev: &ID3D11Device, mon: HMONITOR) -> Result<(Direct3D11CaptureFramePool, GraphicsCaptureSession)> {
    let d: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&dev.cast::<IDXGIDevice>()?)?.cast()?;
    let i = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
    let item: GraphicsCaptureItem = i.CreateForMonitor(mon)?;
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&d, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, item.Size()?)?;
    let s = pool.CreateCaptureSession(&item)?;
    Ok((pool, s))
}
const RED: u32 = 0x0000FF; const BLUE: u32 = 0xFF0000; const GREEN: u32 = 0x00FF00;

fn main() { unsafe {
    let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    let _ = RoInitialize(RO_INIT_MULTITHREADED);
    let f: IDXGIFactory1 = CreateDXGIFactory1().unwrap();
    let mut found = None;
    let mut i = 0;
    while let Ok(a) = f.EnumAdapters1(i) { i += 1;
        let d = a.GetDesc1().unwrap();
        println!("adapter {}", String::from_utf16_lossy(&d.Description).trim_end_matches('\0'));
        let mut j = 0;
        while let Ok(o) = a.EnumOutputs(j) { j += 1; let od = o.GetDesc().unwrap(); println!("  output {:?} attached {}", od.DesktopCoordinates, od.AttachedToDesktop.as_bool()); if found.is_none() { found = Some((a.clone(), o, od.Monitor)); } }
    }
    let Some((a, o, mon)) = found else { println!("no output"); return };
    let (dev, ctx) = device(&a);
    let out: IDXGIOutput1 = o.cast().unwrap();
    if std::env::args().nth(1).as_deref() == Some("second") {
        println!("  another program duplicates at the same time: {:?}", out.DuplicateOutput(&dev).map(|_| "works"));
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("lock") {
        let _ = ctx.cast::<ID3D11Multithread>().unwrap().SetMultithreadProtected(true);
        let dup = out.DuplicateOutput(&dev).unwrap();
        for (what, wait) in [("nobody waits", 0u32), ("a thread waits 50 ms at a time for a picture", 50), ("a thread asks at every refresh", 1)] {
            struct S(IDXGIOutputDuplication); unsafe impl Send for S {}
            let d = S(dup.clone()); let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)); let s2 = stop.clone();
            let t = std::thread::spawn(move || { let d = d; let mut waits = 0; while !s2.load(std::sync::atomic::Ordering::Relaxed) {
                if wait == 0 { std::thread::sleep(Duration::from_millis(5)); continue; }
                let mut i = DXGI_OUTDUPL_FRAME_INFO::default(); let mut r = None; if d.0.AcquireNextFrame(if wait == 1 { 0 } else { wait }, &mut i, &mut r).is_err() { waits += 1; } let _ = d.0.ReleaseFrame(); if wait == 1 { let _ = DwmFlush(); } } waits });
            let t0 = Instant::now(); let mut v: Vec<f64> = (0..200).map(|_| { std::thread::sleep(Duration::from_millis(7)); let b = Instant::now(); ctx.ClearState(); ctx.Flush(); b.elapsed().as_secs_f64() * 1e3 }).collect();
            stop.store(true, std::sync::atomic::Ordering::Relaxed); let waits = t.join().unwrap(); v.sort_by(f64::total_cmp);
            println!("  {what} ({waits} waits ran out in {:.1} s): a draw call takes {:.2} ms median, {:.2} ms at worst of 200", t0.elapsed().as_secs_f64(), v[100], v[199]);
        }
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("hold") {
        let d = out.DuplicateOutput(&dev);
        println!("  holder: {:?}", d.as_ref().map(|_| "holds"));
        std::thread::sleep(Duration::from_secs(120));
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("mode") {
        let n = |i| std::env::args().nth(i).and_then(|a| a.parse::<u32>().ok()).unwrap_or(0);
        let mut e = DEVMODEW { dmSize: std::mem::size_of::<DEVMODEW>() as u16, ..Default::default() };
        let mut k = 0;
        while EnumDisplaySettingsW(None, ENUM_DISPLAY_SETTINGS_MODE(k), &mut e).as_bool() { k += 1; if (e.dmPelsWidth == n(2) && e.dmPelsHeight == n(3)) || (n(2) == 0 && e.dmPelsWidth > 1024) { println!("  mode {}x{}: {:?}", e.dmPelsWidth, e.dmPelsHeight, ChangeDisplaySettingsW(Some(&e), CDS_TYPE(0))); return; } }
        println!("  no such mode"); return;
    }
    let back = window(100, 100, 700, 500);
    let front = window(250, 200, 300, 200);
    fill(back, BLUE); fill(front, RED); sleep(300);
    let t = Instant::now();
    let dup = match out.DuplicateOutput(&dev) { Ok(d) => d, Err(e) => { println!("DuplicateOutput failed: {e}"); return } };
    println!("DuplicateOutput works, {:.1} ms; {:?}", t.elapsed().as_secs_f64() * 1e3, dup.GetDesc().ModeDesc.Format);
    let mut c = Cap { dev: dev.clone(), ctx, out, dup: Some(dup), shot: None };
    println!("a second one in this program: {:?}", c.out.DuplicateOutput(&dev).err().map(|e| e.code()));
    let _ = std::process::Command::new(std::env::current_exe().unwrap()).arg("second").status();
    println!("first picture: {:?}", c.next(1000).err());
    c.drain();
    println!("not excluded: front {:?}, back {:?}", c.px(400, 300), c.px(150, 150));
    SetWindowDisplayAffinity(front, WDA_EXCLUDEFROMCAPTURE).unwrap();
    fill(back, BLUE); fill(front, RED); sleep(200); c.drain();
    println!("EXCLUDED: where front is {:?} (blue 0,0,255 = what is behind), back {:?}", c.px(400, 300), c.px(150, 150));
    fill(back, GREEN); sleep(100); c.drain();
    println!("  behind turned green: {:?}", c.px(400, 300));

    if std::env::args().nth(1).as_deref() == Some("shown") { return shown::run(&mut c, back, front); }
    // quiet screen
    let count = |c: &mut Cap, ms: u64, step: &mut dyn FnMut(u32)| { let t = Instant::now(); let (mut n, mut img, mut k) = (0, 0, 0); let mut rects = 0; while t.elapsed() < Duration::from_millis(ms) { step(k); k += 1; pump(); while let Ok(i) = c.next(0) { n += 1; img += (i.LastPresentTime != 0) as i32; rects += (i.TotalMetadataBufferSize > 0) as i32; } let _ = DwmFlush(); } (k, n, img, rects) };
    println!("quiet screen 2 s (refreshes, frames, with new picture, with changed parts): {:?}", count(&mut c, 2000, &mut |_| ()));
    println!("only the excluded window changes: {:?}", count(&mut c, 2000, &mut |k| fill(front, k * 7 % 256)));
    println!("what is behind changes: {:?}", count(&mut c, 2000, &mut |k| fill(back, (k * 7 % 256) << 8)));

    // delay: change what is behind, until the picture shows it
    for dda in [true, false] {
        let mut times = vec![];
        let w = if dda { None } else { c.dup = None; let (p, s) = wgc(&dev, mon).unwrap(); let _ = s.SetIsBorderRequired(false); s.StartCapture().unwrap(); sleep(300); Some((p, s)) };
        for k in 0..40u32 {
            match &w { None => { while c.next(0).is_ok() {} }, Some((p, _)) => { while let Ok(f) = p.TryGetNextFrame() { let _ = f.Close(); } } }
            let _ = DwmFlush();
            let t = Instant::now();
            fill(back, if k % 2 == 0 { BLUE } else { GREEN });
            loop { if t.elapsed() > Duration::from_millis(500) { break }
                let got = match &w { None => c.next(20).is_ok_and(|i| i.LastPresentTime != 0), Some((p, _)) => p.TryGetNextFrame().map(|f| { let _ = f.Close(); }).is_ok() };
                if got { times.push(t.elapsed().as_secs_f64() * 1e3); break }
                if !dda { std::thread::sleep(Duration::from_micros(200)); } }
            sleep(30);
        }
        times.sort_by(f64::total_cmp);
        println!("{}: change until picture: median {:.1} ms, worst {:.1} ms, {} of 40", if dda { "duplication" } else { "graphics capture" }, times.get(times.len() / 2).unwrap_or(&-1.0), times.last().unwrap_or(&-1.0), times.len());
        if let Some((p, s)) = w { let _ = s.Close(); let _ = p.Close(); }
    }
    // start again, on a quiet screen
    let mut starts = vec![];
    for _ in 0..10 { c.dup = None; sleep(60); let t = Instant::now(); match c.out.DuplicateOutput(&dev) { Ok(d) => c.dup = Some(d), Err(e) => { println!("again: {e}"); return } } let r = c.next(1000); starts.push(format!("{:.0}{}", t.elapsed().as_secs_f64() * 1e3, if r.is_ok() { "" } else { "!" })); }
    println!("start to first picture, ms: {}", starts.join(" ")); println!("  that picture: {:?}", c.px(400, 300));

    // frame around the screen
    let mut d = MONITORINFO { cbSize: 40, ..Default::default() }; let _ = GetMonitorInfoW(mon, &mut d);
    let (w, h) = (d.rcMonitor.right as usize, d.rcMonitor.bottom as usize);
    let edge = |c: &mut Cap, what: &str| { fill(back, BLUE); sleep(700); c.drain(); let dc = GetDC(None); let g = |x, y| { let v = GetPixel(dc, x, y).0; [v as u8, (v >> 8) as u8, (v >> 16) as u8] };
        println!("{what}: left edge {:?} top {:?} right {:?}; same by GDI {:?} {:?}", [c.px(0, h / 2), c.px(2, h / 2)], [c.px(w / 2, 0), c.px(w / 2, 2)], c.px(w - 1, h / 2), g(0, h as i32 / 2), g(w as i32 / 2, 0)); ReleaseDC(None, dc); };
    edge(&mut c, "only duplication");
    for (asked, border) in [(false, false), (false, true), (false, false), (true, false), (true, true), (true, false)] {
        if asked { println!("asked for no border: {:?}", GraphicsCaptureAccess::RequestAccessAsync(GraphicsCaptureAccessKind::Borderless).and_then(|r| r.get())); }
        let (p, s) = wgc(&dev, mon).unwrap(); println!("IsBorderRequired({border}): {:?}, now {:?}", s.SetIsBorderRequired(border).err().map(|e| e.code()), s.IsBorderRequired()); s.StartCapture().unwrap();
        edge(&mut c, &format!("graphics capture, asked {asked}, border {border}")); let _ = s.Close(); let _ = p.Close();
    }
    edge(&mut c, "only duplication again");

    // another resolution
    let mut m = DEVMODEW { dmSize: std::mem::size_of::<DEVMODEW>() as u16, ..Default::default() };
    let _ = EnumDisplaySettingsW(None, ENUM_CURRENT_SETTINGS, &mut m); let old = m;
    let mut k = 0; let mut other = None; let mut e = m;
    while EnumDisplaySettingsW(None, ENUM_DISPLAY_SETTINGS_MODE(k), &mut e).as_bool() { k += 1; if e.dmPelsWidth != old.dmPelsWidth && e.dmPelsWidth >= 1024 { other = Some(e); } }
    if let Some(n) = other { println!("change to {}x{}: {:?}", n.dmPelsWidth, n.dmPelsHeight, ChangeDisplaySettingsW(Some(&n), CDS_TYPE(0)));
        let t = Instant::now(); let mut err = None; while t.elapsed() < Duration::from_secs(3) { if let Err(e) = c.next(50) { if e.code() != DXGI_ERROR_WAIT_TIMEOUT { err = Some(e); break } } }
        println!("  after it: {:?}", err); c.dup = None;
        let t = Instant::now(); let mut tries = 0; while t.elapsed() < Duration::from_secs(5) { tries += 1; match c.out.DuplicateOutput(&dev) { Ok(d) => { c.dup = Some(d); break } Err(e) => { if tries < 3 { println!("  again: {:?}", e.code()); } sleep(50) } } }
        println!("  works again after {tries} tries, {:.0} ms: {}", t.elapsed().as_secs_f64() * 1e3, c.dup.is_some());
        ChangeDisplaySettingsW(Some(&old), CDS_TYPE(0)); }
} }
