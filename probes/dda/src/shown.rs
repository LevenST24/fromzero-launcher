//! When does an excluded window turn black in the picture instead of being left out?
use super::*;
pub unsafe fn run(c: &mut Cap, back: HWND, front: HWND) {
    let look = |c: &mut Cap, what: &str| { fill(back, GREEN); fill(front, RED); sleep(250); c.drain();
        let mut a = 0; let _ = GetWindowDisplayAffinity(front, &mut a);
        let dc = GetDC(None); let m = CreateCompatibleDC(Some(dc)); let b = CreateCompatibleBitmap(dc, 4, 4); SelectObject(m, b.into()); let _ = BitBlt(m, 0, 0, 4, 4, Some(dc), 400, 300, SRCCOPY); let g = GetPixel(m, 1, 1).0; let _ = DeleteDC(m); let _ = DeleteObject(b.into()); ReleaseDC(None, dc);
        println!("  {what}: front place {:?}, by BitBlt {:?}, affinity {a:#x}", c.px(400, 300), [g as u8, (g >> 8) as u8, (g >> 16) as u8]); };
    let set = |a| { let _ = SetWindowDisplayAffinity(front, WINDOW_DISPLAY_AFFINITY(a)); };
    set(0x11); look(c, "excluded");
    for round in 0..3 { let _ = ShowWindow(front, SW_HIDE); sleep(150); let _ = ShowWindow(front, SW_SHOWNOACTIVATE); look(c, &format!("hidden and shown {round}")); }
    set(0x11); look(c, "set again");
    set(0); set(0x11); look(c, "off and on, shown");
    let _ = ShowWindow(front, SW_HIDE); sleep(150); set(0); set(0x11); let _ = ShowWindow(front, SW_SHOWNOACTIVATE); look(c, "off and on while hidden");
    let _ = ShowWindow(front, SW_HIDE); sleep(150); set(0); let _ = ShowWindow(front, SW_SHOWNOACTIVATE); set(0x11); look(c, "off while hidden, on at once after shown");
    let _ = ShowWindow(front, SW_HIDE); sleep(150); let _ = ShowWindow(front, SW_SHOWNOACTIVATE); sleep(100); set(0x11); look(c, "shown, then set again");
    let _ = ShowWindow(front, SW_HIDE); sleep(150); let _ = ShowWindow(front, SW_SHOWNOACTIVATE); set(0); set(0x11); look(c, "shown, then off and on at once");
    let _ = ShowWindow(front, SW_HIDE); sleep(150); let _ = ShowWindow(front, SW_SHOWNOACTIVATE); look(c, "shown again after that");
    let _ = SetWindowPos(front, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED); look(c, "frame changed");
    // a part of the excluded window changes
    let _ = ShowWindow(front, SW_HIDE); sleep(100); let _ = ShowWindow(front, SW_SHOWNOACTIVATE); set(0); set(0x11); sleep(200);
    let dc = GetDC(Some(front)); let br = CreateSolidBrush(COLORREF(0xffffff)); FillRect(dc, &RECT { left: 150, top: 100, right: 152, bottom: 120 }, br); ReleaseDC(Some(front), dc); let _ = GdiFlush(); sleep(200); c.drain();
    println!("  a caret drawn in the excluded window: {:?} beside {:?}", c.px(401, 310), c.px(420, 310));
}
