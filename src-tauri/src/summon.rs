//! Gets the keyboard for a launcher that the hotkey has shown but that Windows
//! has not put in front, as happens over the open Start menu.

use std::time::Duration;

/// How long to go on asking for the keyboard.
const ASK: Duration = Duration::from_secs(1);
/// A closing Start menu may still hand the keyboard to the window before it.
const SETTLED: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Front {
    Launcher,
    Nobody,
    Other(isize),
}

#[derive(Debug, PartialEq)]
enum Step {
    Ask,
    Wait,
    Hide,
    Done,
}

/// What to do about a launcher that was refused the keyboard.
struct Watch {
    /// It was open already, for its settings, which stay when they are left.
    stays: bool,
    in_front_since: Option<Duration>,
    /// What the launcher was refused for.
    over: Front,
}

impl Watch {
    fn new(stays: bool) -> Self {
        Self {
            stays,
            in_front_since: None,
            over: Front::Nobody,
        }
    }

    /// `clicked`: outside the launcher. `at`: since the hotkey.
    fn next(&mut self, front: Front, clicked: bool, at: Duration) -> Step {
        if front == Front::Launcher {
            let since = *self.in_front_since.get_or_insert(at);
            return if at - since < SETTLED {
                Step::Wait
            } else {
                Step::Done
            };
        }
        self.in_front_since = None;
        if !clicked && at < ASK {
            self.over = front;
            return Step::Ask;
        }
        if self.stays {
            return Step::Done;
        }
        if clicked {
            return Step::Hide;
        }
        match (self.over, front) {
            (_, Front::Nobody) => Step::Wait,
            (Front::Nobody, _) => {
                self.over = front;
                Step::Wait
            }
            (over, _) if over == front => Step::Wait,
            // The Start menu was closed, or has opened a program.
            _ => Step::Hide,
        }
    }
}

#[cfg(target_os = "windows")]
pub use on_windows::{refused, watch};

#[cfg(target_os = "windows")]
mod on_windows {
    use super::{Front, Step, Watch, ASK};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::{HWND, POINT};
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS,
        KEYEVENTF_KEYUP, VK_CONTROL, VK_ESCAPE, VK_LBUTTON, VK_LWIN, VK_MBUTTON, VK_MENU,
        VK_RBUTTON, VK_RWIN, VK_SHIFT,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetAncestor, GetClassNameW, GetCursorPos, GetForegroundWindow, IsWindowVisible,
        SetForegroundWindow, WindowFromPoint, GA_ROOT,
    };

    /// The summon that is being watched, 0 for none.
    static WATCHED: AtomicU64 = AtomicU64::new(0);
    static LAST: AtomicU64 = AtomicU64::new(0);

    /// The launcher is open and was not given the keyboard.
    pub fn refused() -> bool {
        WATCHED.load(Ordering::Acquire) != 0
    }

    /// After the hotkey has shown the launcher. `stays`: it was open already.
    pub fn watch(window: &tauri::WebviewWindow, stays: bool) {
        let Ok(own) = window.hwnd().map(|own| own.0 as isize) else {
            return;
        };
        if front(own) == Front::Launcher {
            WATCHED.store(0, Ordering::Release);
            return;
        }
        let summon = LAST.fetch_add(1, Ordering::AcqRel) + 1;
        WATCHED.store(summon, Ordering::Release);
        let window = window.clone();
        // Not on the window's own thread: a program that hangs could hold it up.
        std::thread::spawn(move || {
            follow(&window, own, stays, summon);
            let _ = WATCHED.compare_exchange(summon, 0, Ordering::AcqRel, Ordering::Acquire);
        });
    }

    fn follow(window: &tauri::WebviewWindow, own: isize, stays: bool, summon: u64) {
        let start = Instant::now();
        let mut watch = Watch::new(stays);
        // The search may need one to clear its box and one to close. Not at
        // once: the second must not reach the program behind it.
        let mut escapes = [0, 300].map(Duration::from_millis).into_iter().peekable();
        let _ = clicked_elsewhere(own); // Clicks from before do not count.
        while WATCHED.load(Ordering::Acquire) == summon {
            // SAFETY: plain call.
            if !unsafe { IsWindowVisible(hwnd(own)) }.as_bool() {
                return crate::idle::rest(window);
            }
            let at = start.elapsed();
            match watch.next(front(own), clicked_elsewhere(own), at) {
                Step::Ask => ask(own, || escapes.next_if(|&from| at >= from).is_some()),
                Step::Wait => {}
                Step::Hide => {
                    let _ = window.hide();
                    // It never had the focus, so losing it does not do this.
                    return crate::idle::rest(window);
                }
                Step::Done => return,
            }
            std::thread::sleep(Duration::from_millis(if at < ASK { 40 } else { 100 }));
        }
    }

    fn hwnd(window: isize) -> HWND {
        HWND(window as *mut _)
    }

    fn front(own: isize) -> Front {
        // SAFETY: plain call.
        match unsafe { GetForegroundWindow() }.0 as isize {
            0 => Front::Nobody,
            window if window == own => Front::Launcher,
            window => Front::Other(window),
        }
    }

    /// Whether a mouse button went down outside the launcher since the last call.
    fn clicked_elsewhere(own: isize) -> bool {
        // SAFETY: plain calls; `mouse` outlives its call.
        unsafe {
            let mut clicked = false;
            for button in [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON] {
                // Down now, or pressed since the last look.
                clicked |= GetAsyncKeyState(button.0.into()) != 0;
            }
            let mut mouse = POINT::default();
            clicked
                && GetCursorPos(&mut mouse).is_ok()
                && GetAncestor(WindowFromPoint(mouse), GA_ROOT) != hwnd(own)
        }
    }

    /// The Start menu, the search, the notifications and the quick settings
    /// keep every program from the front until they are closed.
    fn is_menu_of_windows(window: HWND) -> bool {
        let mut class = [0; 64];
        // SAFETY: the buffer's real length is passed along with it.
        let len = unsafe { GetClassNameW(window, &mut class) };
        let class = String::from_utf16_lossy(&class[..len.max(0) as usize]);
        ["Windows.UI.Core.CoreWindow", "ControlCenterWindow"].contains(&class.as_str())
    }

    /// Presses Esc, for the menu that is in front. The keys of the hotkey may
    /// still be down, and Ctrl+Esc would open the Start menu again.
    fn press_escape() {
        let key = |key, flags| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: key,
                    dwFlags: flags,
                    ..Default::default()
                },
            },
        };
        let held = [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN].into_iter();
        // SAFETY: plain call.
        let held = held.filter(|k| unsafe { GetAsyncKeyState(k.0.into()) } < 0);
        let mut keys: Vec<_> = held.map(|k| key(k, KEYEVENTF_KEYUP)).collect();
        keys.push(key(VK_ESCAPE, KEYBD_EVENT_FLAGS(0)));
        keys.push(key(VK_ESCAPE, KEYEVENTF_KEYUP));
        // SAFETY: the size is that of one entry.
        unsafe { SendInput(&keys, std::mem::size_of::<INPUT>() as i32) };
    }

    /// Asks Windows to put the launcher in front. `may_escape`: whether a menu
    /// may be closed for that now.
    fn ask(own: isize, may_escape: impl FnOnce() -> bool) {
        // SAFETY: plain calls.
        let front = unsafe {
            let _ = SetForegroundWindow(hwnd(own));
            GetForegroundWindow()
        };
        if front != hwnd(own) && is_menu_of_windows(front) && may_escape() {
            press_escape();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: Front = Front::Other(1);
    const EDITOR: Front = Front::Other(2);

    fn ms(at: u64) -> Duration {
        Duration::from_millis(at)
    }

    #[test]
    fn asks_until_the_launcher_has_the_keyboard_for_good() {
        let mut watch = Watch::new(false);
        assert_eq!(watch.next(START, false, ms(0)), Step::Ask);
        assert_eq!(watch.next(Front::Launcher, false, ms(40)), Step::Wait);
        // The Start menu closed and gave the keyboard back.
        assert_eq!(watch.next(EDITOR, false, ms(80)), Step::Ask);
        assert_eq!(watch.next(Front::Nobody, false, ms(120)), Step::Ask);
        assert_eq!(watch.next(Front::Launcher, false, ms(160)), Step::Wait);
        assert_eq!(watch.next(Front::Launcher, false, ms(460)), Step::Done);
    }

    #[test]
    fn a_click_elsewhere_hides_it() {
        for (front, at) in [(START, 80), (EDITOR, 80), (START, 5000), (EDITOR, 5000)] {
            let mut watch = Watch::new(false);
            assert_eq!(watch.next(START, false, ms(0)), Step::Ask);
            assert_eq!(watch.next(front, true, ms(at)), Step::Hide);
        }
    }

    #[test]
    fn refused_for_good_it_goes_with_the_start_menu() {
        let mut watch = Watch::new(false);
        assert_eq!(watch.next(START, false, ms(960)), Step::Ask);
        assert_eq!(watch.next(START, false, ms(1000)), Step::Wait);
        assert_eq!(watch.next(START, false, ms(9000)), Step::Wait);
        assert_eq!(watch.next(Front::Nobody, false, ms(9100)), Step::Wait);
        // Does not take the keyboard from what the user has opened there.
        assert_eq!(watch.next(EDITOR, false, ms(9200)), Step::Hide);
    }

    #[test]
    fn open_settings_stay() {
        for clicked in [true, false] {
            let mut watch = Watch::new(true);
            assert_eq!(watch.next(EDITOR, false, ms(0)), Step::Ask);
            assert_eq!(watch.next(EDITOR, clicked, ms(1000)), Step::Done);
        }
    }
}
