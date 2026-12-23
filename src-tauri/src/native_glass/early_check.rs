//! Tests of the D3D11 device made ahead of `init`.

use super::*;

/// It is made for the primary monitor, and taken only for that one.
#[test]
fn the_early_device_is_for_the_primary_monitor_only() {
    use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTOPRIMARY};
    let primary = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    let early = Early::make();
    assert!(early.monitor == primary);
    assert!(early.made.is_ok(), "{:?}", early.made.as_ref().err());
    assert!(early.take(primary).is_some());
    let other = HMONITOR(std::ptr::null_mut());
    assert!(Early::make().take(other).is_none());
}
