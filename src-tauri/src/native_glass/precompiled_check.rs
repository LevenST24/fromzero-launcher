//! Tests of the precompiled glass shaders: the code build.rs put into the
//! program is what a compile here makes, the driver takes it, and code it
//! refuses falls back to the shaders compiled at start.

use super::*;

/// The code build.rs put into the program is the code a compile here
/// makes: same compiler on this machine, same sources, same options.
#[test]
fn precompiled_shaders_match_a_compile_here() {
    let pre = PRECOMPILED
        .as_ref()
        .expect("build.rs did not precompile the glass shaders");
    let here = compiled().expect("compile");
    assert!(pre.precompiled && !here.precompiled);
    let pairs = [
        ("VSMain", &pre.vs, &here.vs),
        ("PSMain", &pre.ps, &here.ps),
        ("PSCompare", &pre.cmp, &here.cmp),
        ("PSTone", &pre.tone, &here.tone),
    ];
    for (entry, p, h) in pairs {
        assert!(p == h, "{entry} differs");
    }
    for (i, (p, h)) in pre.motion.iter().zip(&here.motion).enumerate() {
        assert!(p == h, "motion shader {i} differs");
    }
}

/// A hidden window and the two events `Gpu::new` takes.
struct Host {
    hwnd: HWND,
    lost: HANDLE,
    done: HANDLE,
}

impl Host {
    fn new() -> Host {
        use windows::core::w;
        use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, WINDOW_EX_STYLE, WS_POPUP};
        unsafe {
            let _ = CoIncrementMTAUsage();
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("glass test"),
                WS_POPUP,
                0,
                0,
                64,
                64,
                None,
                None,
                None,
                None,
            )
            .expect("window");
            let event = || CreateEventW(None, false, false, PCWSTR::null()).expect("event");
            Host {
                hwnd,
                lost: event(),
                done: event(),
            }
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;
        unsafe {
            let _ = DestroyWindow(self.hwnd);
            let _ = CloseHandle(self.lost);
            let _ = CloseHandle(self.done);
        }
    }
}

/// The driver takes the code build.rs compiled.
#[test]
fn the_driver_takes_the_precompiled_shaders() {
    let _alone = lock(&crate::shell::SYSTEM_FOLDERS);
    let host = Host::new();
    let pre = PRECOMPILED.as_ref().expect("precompiled");
    let refused = std::cell::Cell::new(false);
    let gpu = Gpu::create(host.hwnd, host.lost, host.done, pre, &refused);
    assert!(!refused.get());
    assert!(gpu.is_ok(), "{:?}", gpu.err());
}

/// Code the driver refuses: the glass is made with the shaders compiled
/// here, and keeps them.
#[test]
fn refused_shaders_fall_back_to_a_compile_here() {
    let _alone = lock(&crate::shell::SYSTEM_FOLDERS);
    let host = Host::new();
    const BAD: &[u8] = &[0; 64];
    let bad = Code {
        vs: Bytes::Borrowed(BAD),
        ps: Bytes::Borrowed(BAD),
        cmp: Bytes::Borrowed(BAD),
        tone: Bytes::Borrowed(BAD),
        motion: std::array::from_fn(|_| Bytes::Borrowed(BAD)),
        precompiled: true,
    };
    let refused = std::cell::Cell::new(false);
    let gpu = Gpu::create(host.hwnd, host.lost, host.done, &bad, &refused);
    assert!(gpu.is_err() && refused.get());
    drop(gpu);
    let gpu = Gpu::with_code(host.hwnd, host.lost, host.done, &bad);
    assert!(gpu.is_ok(), "{:?}", gpu.err());
    assert!(REFUSED.load(Ordering::Relaxed));
    assert!(!code().expect("code").precompiled);
}
