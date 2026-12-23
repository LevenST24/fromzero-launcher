//! Windows shell objects read in-process: shortcut targets and file icons.
//!
//! Both used to go through a hidden PowerShell, which costs far more to start
//! than the work itself, on every launch.

use std::path::Path;
use windows::core::{Interface, Result, PCWSTR, PWSTR};
use windows::Win32::Foundation::{ERROR_CANCELLED, SIZE};
use windows::Win32::Graphics::Gdi::{
    DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, DIB_RGB_COLORS, HBITMAP,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IBindCtx, IPersistFile,
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, STGM_READ,
};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN, THREAD_MODE_BACKGROUND_END,
};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, ExtractAssociatedIconW, FOLDERID_AppsFolder, IEnumShellItems, IShellItem,
    IShellItemImageFactory, IShellLinkW, SHCreateItemFromParsingName, SHGetKnownFolderItem,
    ShellLink, KF_FLAG_DEFAULT, SIGDN, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
    SIIGBF_ICONONLY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GetIconInfo, PrivateExtractIconsW, HICON, ICONINFO,
};

const MAX_PATH: usize = 260;

fn wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

fn until_nul(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

/// Lets the program that is opened next come to the front. One that runs already
/// is only told so by its second start, and Windows would let it flash in the
/// taskbar instead. Holds until the next key or click.
pub fn let_next_to_front() {
    use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY};
    // SAFETY: plain call. Refused if the launcher is not in front itself.
    let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
}

/// Opens a file, folder, shortcut or address like a double click in Explorer
/// does, in the folder `directory` if given. Returns once it is opened: after
/// the user has answered, if Windows asks for administrator rights. So not for
/// the UI thread.
pub fn open(target: &str, directory: Option<&Path>) -> Result<()> {
    use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW};
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    crate::environment::follow();
    let _com = ComApartment::enter();
    let target = wide(&within_reach(Path::new(target)));
    let directory = directory.map(|folder| wide(&within_reach(folder)));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        // This thread has no message loop and may end right after.
        fMask: SEE_MASK_NOASYNC,
        lpFile: PCWSTR(target.as_ptr()),
        lpDirectory: directory
            .as_ref()
            .map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr())),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    let_next_to_front();
    // SAFETY: the strings are NUL-terminated and outlive the call.
    match unsafe { ShellExecuteExW(&mut info) } {
        // The user said no to Windows' question for administrator rights.
        Err(e) if e.code() == ERROR_CANCELLED.to_hresult() => Ok(()),
        result => result,
    }
}

/// Opens the folder that holds `item` in Explorer, with the item selected.
pub fn show_in_folder(item: &Path) -> Result<()> {
    use windows::Win32::UI::Shell::{SHOpenFolderAndSelectItems, SHParseDisplayName};

    let item = &within_reach(item);
    let _com = ComApartment::enter();
    let_next_to_front();
    let name = wide(item);
    let mut id = std::ptr::null_mut();
    // SAFETY: `name` is NUL-terminated; the id is freed once, after its use.
    unsafe {
        SHParseDisplayName(PCWSTR(name.as_ptr()), None::<&IBindCtx>, &mut id, 0, None)?;
        let result = SHOpenFolderAndSelectItems(id, None, 0);
        CoTaskMemFree(Some(id.cast()));
        result
    }
}

/// The path as programs can take it. Most of them, and the shell's own functions,
/// know only paths of less than 260 characters. Then the folders above go by
/// their short names, as "DOCUME~1", which only some drives have. The file keeps
/// its own, whose ending decides what opens it.
fn within_reach(path: &Path) -> std::path::PathBuf {
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::Storage::FileSystem::GetShortPathNameW;

    let whole = || path.to_path_buf();
    // Not for addresses.
    let is_file = path.as_os_str().as_encoded_bytes().get(1..3) == Some(b":\\");
    if wide(path).len() <= MAX_PATH || !is_file {
        return whole();
    }
    let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
        return whole();
    };
    let long = wide(&Path::new(r"\\?\").join(folder));
    let mut short = vec![0; long.len()];
    // SAFETY: `long` ends with a zero, and the binding passes the real length
    // of `short`.
    let len = unsafe { GetShortPathNameW(PCWSTR(long.as_ptr()), Some(&mut short)) } as usize;
    let Some(short) = short.get(..len).and_then(|s| s.strip_prefix(&long[..4])) else {
        return whole();
    };
    std::path::PathBuf::from(std::ffi::OsString::from_wide(short)).join(name)
}

/// Yields CPU, disk and memory to everything else until dropped.
pub struct BackgroundPriority(bool);

impl BackgroundPriority {
    pub fn begin() -> Self {
        // SAFETY: only changes the calling thread's own scheduling.
        Self(unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN).is_ok() })
    }
}

impl Drop for BackgroundPriority {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: as above; ends the mode `begin` entered on this thread.
            let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_END) };
        }
    }
}

/// Reads .lnk files. One link object and one buffer serve all of them.
pub struct ShortcutReader {
    link: IShellLinkW,
    file: IPersistFile,
    buf: Vec<u16>,
    /// Last: fields drop in order, and the interfaces must go first.
    _com: ComApartment,
}

/// COM on the current thread until dropped. The raw pointer keeps it there.
pub struct ComApartment(bool, std::marker::PhantomData<*const ()>);

impl ComApartment {
    /// If the thread already lives in another kind of apartment, the
    /// initialization is refused and that one is used.
    pub fn enter() -> Self {
        // SAFETY: balanced by `drop` on the same thread (not Send).
        let ok = unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_ok()
        };
        Self(ok, std::marker::PhantomData)
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances the successful CoInitializeEx in `enter`.
            unsafe { CoUninitialize() };
        }
    }
}

impl ShortcutReader {
    pub fn new() -> Result<Self> {
        let com = ComApartment::enter();
        // SAFETY: plain COM calls inside the apartment.
        unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            let file = link.cast()?;
            Ok(Self {
                link,
                file,
                // The longest command line a shortcut can hold.
                buf: vec![0; 32768],
                _com: com,
            })
        }
    }

    /// Target path and arguments. The target is empty for shortcuts to shell
    /// items that are not files.
    pub fn read(&mut self, path: &Path) -> Result<(String, String)> {
        let name = wide(path);
        // SAFETY: `name` is NUL-terminated and outlives the call; the
        // interface is told the buffer's real length.
        unsafe {
            self.file.Load(PCWSTR(name.as_ptr()), STGM_READ)?;
            self.buf[0] = 0;
            let target = match self
                .link
                .GetPath(&mut self.buf[..MAX_PATH], std::ptr::null_mut(), 0)
            {
                Ok(()) => until_nul(&self.buf[..MAX_PATH]),
                Err(_) => String::new(),
            };
            self.buf[0] = 0;
            let arguments = match self.link.GetArguments(&mut self.buf) {
                Ok(()) => until_nul(&self.buf),
                Err(_) => String::new(),
            };
            Ok((target, arguments))
        }
    }

    /// The name Windows shows for a file, which a desktop.ini next to it can
    /// set for each language.
    pub fn shown_name(&self, path: &Path) -> Result<String> {
        let path = wide(path);
        // SAFETY: `path` is NUL-terminated and outlives the call, which is
        // made inside the apartment.
        let item: IShellItem =
            unsafe { SHCreateItemFromParsingName(PCWSTR(path.as_ptr()), None::<&IBindCtx>)? };
        item_name(&item, SIGDN_NORMALDISPLAY)
    }
}

fn item_name(item: &IShellItem, form: SIGDN) -> Result<String> {
    // SAFETY: the shell hands over a NUL-terminated string to be freed.
    unsafe {
        let name: PWSTR = item.GetDisplayName(form)?;
        let text = name.to_string();
        CoTaskMemFree(Some(name.0.cast()));
        Ok(text?)
    }
}

/// Name and id of every packaged app (Microsoft Store apps, Calculator,
/// Terminal, …). They have no shortcut files in the Start Menu.
pub fn packaged_apps() -> Result<Vec<(String, String)>> {
    let _com = ComApartment::enter();
    let mut apps = Vec::new();
    // SAFETY: plain COM calls inside the apartment, which outlives the objects.
    unsafe {
        let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)?;
        let items: IEnumShellItems = folder.BindToHandler(None::<&IBindCtx>, &BHID_EnumItems)?;
        loop {
            let mut next = [None];
            items.Next(&mut next, None)?;
            let [Some(item)] = next else { break };
            // The folder also lists the desktop programs. Only the id of a
            // packaged app has the form "package family!app".
            let Ok(id) = item_name(&item, SIGDN_PARENTRELATIVEPARSING) else {
                continue;
            };
            if !id.contains('!') {
                continue;
            }
            if let Ok(name) = item_name(&item, SIGDN_NORMALDISPLAY) {
                apps.push((name, id));
            }
        }
    }
    Ok(apps)
}

/// Saves the shell's own picture for `path`: a file, or a packaged app as
/// "shell:AppsFolder\\id".
pub fn save_shell_icon(
    _com: &ComApartment,
    path: &str,
    png: &Path,
) -> std::result::Result<(), String> {
    let name = wide(Path::new(path));
    // SAFETY: `name` is NUL-terminated and outlives the call; `Bitmap` frees
    // the image.
    let bitmap = unsafe {
        SHCreateItemFromParsingName::<_, _, IShellItemImageFactory>(
            PCWSTR(name.as_ptr()),
            None::<&IBindCtx>,
        )
        .and_then(|item| item.GetImage(SIZE { cx: 256, cy: 256 }, SIIGBF_ICONONLY))
    };
    let bitmap = Bitmap(bitmap.map_err(|e| e.to_string())?);
    let (w, h, color) = pixels(&bitmap).ok_or("icon has no pixels")?;
    save_png(w, h, &straight_alpha(to_rgba(color, None)), png)
}

/// The shell's images have their colours already multiplied by alpha.
fn straight_alpha(mut rgba: Vec<u8>) -> Vec<u8> {
    for p in rgba.chunks_exact_mut(4).filter(|p| p[3] != 0) {
        let alpha = u32::from(p[3]);
        for c in &mut p[..3] {
            *c = ((u32::from(*c) * 255 + alpha / 2) / alpha).min(255) as u8;
        }
    }
    rgba
}

impl ShortcutReader {
    /// The file and the number of the icon that the shortcut itself names, as
    /// those of web apps and of programs behind an updater do.
    fn own_icon(&mut self, path: &Path) -> Option<(String, i32)> {
        let name = wide(path);
        let mut index = 0;
        self.buf[0] = 0;
        // SAFETY: as in `read`.
        unsafe {
            self.file.Load(PCWSTR(name.as_ptr()), STGM_READ).ok()?;
            self.link.GetIconLocation(&mut self.buf, &mut index).ok()?;
        }
        let file = until_nul(&self.buf);
        (!file.is_empty()).then(|| (crate::commands::expand_variables(file), index))
    }

    /// Saves the icon that Windows shows for a shortcut to `target`.
    pub fn save_icon(
        &mut self,
        path: &Path,
        target: &Path,
        png: &Path,
    ) -> std::result::Result<(), String> {
        if let Some((file, index)) = self.own_icon(path) {
            if save_icon_number(Path::new(&file), Some(index), png).is_ok() {
                return Ok(());
            }
        }
        // To something that is not a file, such as the Control Panel.
        if path == target && save_shell_icon(&self._com, &path.to_string_lossy(), png).is_ok() {
            return Ok(());
        }
        save_icon(&self._com, target, png)
    }
}

struct Icon(HICON);

impl Drop for Icon {
    fn drop(&mut self) {
        // SAFETY: this type owns the handle.
        let _ = unsafe { DestroyIcon(self.0) };
    }
}

struct Bitmap(HBITMAP);

impl Drop for Bitmap {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: GetIconInfo hands its bitmaps over to the caller.
            let _ = unsafe { DeleteObject(self.0.into()) };
        }
    }
}

/// The icon of that number in the file at 256 px; a negative one is a resource
/// id. Without a number the first, or else the one Windows associates with the
/// file.
fn load_icon(path: &Path, number: Option<i32>) -> Option<Icon> {
    let name = wide(path);
    if name.len() > MAX_PATH {
        return None;
    }
    let mut buf = [0u16; MAX_PATH];
    buf[..name.len()].copy_from_slice(&name);
    let mut icons = [HICON::default()];
    // SAFETY: both calls get a NUL-terminated MAX_PATH buffer. The binding
    // types ExtractAssociatedIconW's as 128 long, but it is an in/out path
    // that Windows treats as MAX_PATH long.
    unsafe {
        let n = PrivateExtractIconsW(
            &buf,
            number.unwrap_or(0),
            256,
            256,
            Some(&mut icons),
            None,
            0,
        );
        if n > 0 && n != u32::MAX && !icons[0].is_invalid() {
            return Some(Icon(icons[0]));
        }
        if number.is_some() {
            return None;
        }
        let mut index = 0u16;
        let icon = ExtractAssociatedIconW(
            None,
            &mut *buf.as_mut_ptr().cast::<[u16; 128]>(),
            &mut index,
        );
        (!icon.is_invalid()).then_some(Icon(icon))
    }
}

/// A bitmap's pixels as top-down BGRA.
fn pixels(bitmap: &Bitmap) -> Option<(usize, usize, Vec<u8>)> {
    if bitmap.0.is_invalid() {
        return None;
    }
    // SAFETY: `bm` and `out` match the sizes passed along with them.
    unsafe {
        let mut bm = BITMAP::default();
        let size = std::mem::size_of::<BITMAP>() as i32;
        if GetObjectW(bitmap.0.into(), size, Some((&mut bm as *mut BITMAP).cast())) == 0 {
            return None;
        }
        let (w, h) = (bm.bmWidth, bm.bmHeight.abs());
        if w <= 0 || h <= 0 {
            return None;
        }
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut out = vec![0u8; w as usize * h as usize * 4];
        let dc = GetDC(None);
        let lines = GetDIBits(
            dc,
            bitmap.0,
            0,
            h as u32,
            Some(out.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, dc);
        (lines == h).then_some((w as usize, h as usize, out))
    }
}

/// Straight-alpha RGBA from an icon's colour and mask bitmaps (top-down BGRA).
/// Icons without an alpha channel are cut out by the mask, where white means
/// transparent.
fn to_rgba(mut color: Vec<u8>, mask: Option<&[u8]>) -> Vec<u8> {
    let has_alpha = color.chunks_exact(4).any(|p| p[3] != 0);
    for (i, p) in color.chunks_exact_mut(4).enumerate() {
        p.swap(0, 2);
        if !has_alpha {
            let hidden = mask.and_then(|m| m.get(i * 4)).is_some_and(|&v| v != 0);
            p[3] = if hidden { 0 } else { 255 };
        }
    }
    color
}

/// Saves the icon of `file` as a PNG at `png`, which appears only once
/// complete. Icons of files like .msc and .url come from shell handlers, which
/// need COM; without it Windows returns a blank page.
pub fn save_icon(_com: &ComApartment, file: &Path, png: &Path) -> std::result::Result<(), String> {
    save_icon_number(file, None, png)
}

fn save_icon_number(
    file: &Path,
    number: Option<i32>,
    png: &Path,
) -> std::result::Result<(), String> {
    // Windows has a generic icon even for files that do not exist.
    if !file.is_file() {
        return Err("no such file".into());
    }
    let icon = load_icon(file, number).ok_or("no icon")?;
    let mut info = ICONINFO::default();
    // SAFETY: the icon is alive; the bitmaps are freed by `Bitmap`.
    unsafe { GetIconInfo(icon.0, &mut info) }.map_err(|e| e.to_string())?;
    let (color, mask) = (Bitmap(info.hbmColor), Bitmap(info.hbmMask));
    let mask = pixels(&mask);
    let (w, h, rgba) = match pixels(&color) {
        Some((w, h, color)) => {
            let mask = mask.filter(|m| (m.0, m.1) == (w, h));
            (w, h, to_rgba(color, mask.as_ref().map(|m| m.2.as_slice())))
        }
        // Black and white icons keep the mask and the image in one bitmap,
        // one above the other.
        None => {
            let (w, h, both) = mask.ok_or("icon has no pixels")?;
            let (mask, image) = both.split_at(w * (h / 2) * 4);
            let image = image[..mask.len()].to_vec();
            (w, h / 2, to_rgba(image, Some(mask)))
        }
    };
    save_png(w, h, &rgba, png)
}

/// Writes the file under another name first, so that it appears complete.
fn save_png(w: usize, h: usize, rgba: &[u8], png: &Path) -> std::result::Result<(), String> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, w as u32, h as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .and_then(|mut writer| writer.write_image_data(rgba))
        .map_err(|e| e.to_string())?;
    let tmp = png.with_extension("tmp");
    std::fs::write(&tmp, bytes)
        .and_then(|()| std::fs::rename(&tmp, png))
        .map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            e.to_string()
        })
}

/// Whether this is a computer with Modern Standby, as most laptops of the last
/// years are. They have no other sleep: Windows refuses `SetSuspendState`
/// there, or hibernates, and goes to sleep when the screen is switched off.
fn has_modern_standby() -> bool {
    use windows::Win32::System::Power::{GetPwrCapabilities, SYSTEM_POWER_CAPABILITIES};
    let mut capabilities = SYSTEM_POWER_CAPABILITIES::default();
    // SAFETY: `capabilities` outlives the call.
    unsafe { GetPwrCapabilities(&mut capabilities) && capabilities.AoAc }
}

/// Puts the computer to sleep. `window` is any window of the program.
pub fn sleep(window: isize) -> Result<()> {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::System::Power::SetSuspendState;
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, SC_MONITORPOWER, WM_SYSCOMMAND};
    if has_modern_standby() {
        // Letting go of the Enter key that chose this would switch the screen
        // on again.
        std::thread::sleep(std::time::Duration::from_secs(1));
        const OFF: LPARAM = LPARAM(2);
        let window = windows::Win32::Foundation::HWND(window as *mut _);
        // SAFETY: a message without pointers.
        return unsafe {
            PostMessageW(
                Some(window),
                WM_SYSCOMMAND,
                WPARAM(SC_MONITORPOWER as usize),
                OFF,
            )
        };
    }
    // Not through rundll32: it calls every function with a window handle first,
    // which this one takes for "hibernate".
    // SAFETY: only takes values.
    if unsafe { SetSuspendState(false, false, false) } {
        Ok(())
    } else {
        Err(windows::core::Error::from_win32())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alpha_comes_from_the_icon_or_else_from_its_mask() {
        // BGRA in, RGBA out; an existing alpha channel wins over the mask.
        let mask = [255, 255, 255, 0, 0, 0, 0, 0];
        assert_eq!(
            to_rgba(vec![1, 2, 3, 9, 4, 5, 6, 0], Some(&mask)),
            [3, 2, 1, 9, 6, 5, 4, 0]
        );
        assert_eq!(
            to_rgba(vec![1, 2, 3, 0, 4, 5, 6, 0], Some(&mask)),
            [3, 2, 1, 0, 6, 5, 4, 255]
        );
    }

    #[test]
    fn multiplied_colours_are_restored() {
        assert_eq!(
            straight_alpha(vec![64, 128, 0, 128, 9, 9, 9, 0, 200, 10, 0, 255]),
            [128, 255, 0, 128, 9, 9, 9, 0, 200, 10, 0, 255]
        );
    }

    #[test]
    fn scripts_start_in_their_own_folder() {
        let dir = std::env::temp_dir().join(format!("fz open & run {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("write here.cmd");
        std::fs::write(&script, "@echo off\r\necho done> ran.txt\r\n").unwrap();
        open(script.to_str().unwrap(), script.parent()).unwrap();
        let ran = dir.join("ran.txt");
        let found = (0..100).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(100));
            ran.is_file()
        });
        let _ = std::fs::remove_dir_all(&dir);
        assert!(found);
    }

    #[test]
    fn files_below_long_folder_names_open() {
        let temp = std::env::temp_dir().canonicalize().unwrap();
        let dir = temp.join(format!("fz long {}", std::process::id()));
        let folder = dir.join("项目资料".repeat(30)).join("文件夹".repeat(40));
        std::fs::create_dir_all(&folder).unwrap();
        let script = folder.join("在这里 写.cmd");
        std::fs::write(&script, "@echo off\r\necho done> ran.txt\r\n").unwrap();
        let path = crate::commands::clean_path_str(script.to_string_lossy().into_owned());
        let short = within_reach(Path::new(&path));
        assert!(wide(Path::new(&path)).len() > MAX_PATH);
        assert!(
            short.is_file() && short.ends_with("在这里 写.cmd"),
            "{short:?}"
        );
        // Some drives have no short names.
        if wide(&short).len() <= MAX_PATH {
            open(&path, Path::new(&path).parent()).unwrap();
            let ran = folder.join("ran.txt");
            let found = (0..100).any(|_| {
                std::thread::sleep(std::time::Duration::from_millis(100));
                ran.is_file()
            });
            assert!(found);
        } else {
            println!("no short names on this drive");
        }
        let _ = std::fs::remove_dir_all(&dir);
        // Everything else stays as it is.
        let address = format!("https://example.com/?q={}", "a".repeat(300));
        assert_eq!(within_reach(Path::new(&address)), Path::new(&address));
    }

    #[test]
    fn packaged_apps_have_names_ids_and_icons() {
        // Every desktop Windows has some, Settings at least.
        let started = std::time::Instant::now();
        let apps = packaged_apps().unwrap();
        println!(
            "{} packaged apps in {:?}: {apps:?}",
            apps.len(),
            started.elapsed()
        );
        assert!(!apps.is_empty());
        assert!(apps
            .iter()
            .all(|(name, id)| !name.is_empty() && id.contains('!')));
        let png = std::env::temp_dir().join(format!("fz-tile-{}.png", std::process::id()));
        let com = ComApartment::enter();
        save_shell_icon(&com, &format!("shell:AppsFolder\\{}", apps[0].1), &png).unwrap();
        let bytes = std::fs::read(&png).unwrap();
        std::fs::remove_file(&png).unwrap();
        assert_eq!(&bytes[1..4], b"PNG");
        assert!(save_shell_icon(&com, "shell:AppsFolder\\none!App", &png).is_err());
    }

    #[test]
    fn shortcut_round_trip_and_icon() {
        use windows::core::HSTRING;
        use windows::Win32::UI::Shell::SHSetLocalizedName;
        let dir = std::env::temp_dir().join(format!("fz-shell-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = std::env::var("SystemRoot").unwrap() + "\\System32\\notepad.exe";
        let lnk = dir.join("记事本.lnk");
        let mut reader = ShortcutReader::new().unwrap();
        // SAFETY: strings outlive the calls.
        unsafe {
            reader.link.SetPath(&HSTRING::from(&target)).unwrap();
            reader
                .link
                .SetArguments(&HSTRING::from("--a \"b c\""))
                .unwrap();
            reader
                .file
                .Save(&HSTRING::from(lnk.as_path()), true)
                .unwrap();
        }
        let (path, arguments) = ShortcutReader::new().unwrap().read(&lnk).unwrap();
        assert_eq!(path.to_lowercase(), target.to_lowercase());
        assert_eq!(arguments, "--a \"b c\"");

        // Shortcuts and folders open; what is not there is an error.
        // SAFETY: as above.
        unsafe {
            let whoami = std::env::var("SystemRoot").unwrap() + "\\System32\\whoami.exe";
            reader.link.SetPath(&HSTRING::from(&whoami)).unwrap();
            reader.link.SetArguments(&HSTRING::new()).unwrap();
            let lnk = dir.join("whoami.lnk");
            reader
                .file
                .Save(&HSTRING::from(lnk.as_path()), true)
                .unwrap();
            open(lnk.to_str().unwrap(), None).unwrap();
        }

        assert!(show_in_folder(&dir.join("missing")).is_err());

        // A desktop.ini names Windows' own shortcuts in the user's language.
        assert_eq!(reader.shown_name(&lnk).unwrap(), "记事本");
        let named = dir.join("named").join("file name.lnk");
        std::fs::create_dir(named.parent().unwrap()).unwrap();
        std::fs::copy(&lnk, &named).unwrap();
        // SAFETY: as above.
        unsafe {
            // "Desktop", "桌面", …
            let module = HSTRING::from("%SystemRoot%\\system32\\shell32.dll");
            SHSetLocalizedName(&HSTRING::from(named.as_path()), &module, 21769).unwrap();
        }
        let shown = reader.shown_name(&named).unwrap();
        assert!(!shown.is_empty() && shown != "file name", "{shown}");

        std::fs::write(dir.join("broken.lnk"), b"x").unwrap();
        assert!(reader.read(&dir.join("broken.lnk")).is_err());

        let com = ComApartment::enter();
        let png = dir.join("icon.png");
        save_icon(&com, Path::new(&target), &png).unwrap();
        let bytes = std::fs::read(&png).unwrap();
        assert_eq!(&bytes[1..4], b"PNG");
        assert_eq!(&bytes[16..24], &[0, 0, 1, 0, 0, 0, 1, 0]);
        // Files without an icon of their own get the associated one.
        let text = dir.join("a.txt");
        std::fs::write(&text, b"x").unwrap();
        save_icon(&com, &text, &dir.join("text.png")).unwrap();
        assert!(save_icon(&com, &dir.join("missing.exe"), &dir.join("no.png")).is_err());
        assert!(!dir.join("no.png").exists());

        // A shortcut's own icon wins over its target's.
        let shell32 = Path::new(&target).with_file_name("shell32.dll");
        let picture = |number: i32| {
            let png = dir.join(format!("{number}.png"));
            save_icon_number(&shell32, Some(number), &png).unwrap();
            std::fs::read(&png).unwrap()
        };
        // The folder there is the fourth icon and has the id 4.
        let folder = picture(-4);
        assert!(folder == picture(3) && folder != picture(0));
        let lnk = dir.join("web app.lnk");
        // SAFETY: as above.
        unsafe {
            let file = HSTRING::from("%SystemRoot%\\System32\\shell32.dll");
            reader.link.SetPath(&HSTRING::from(&target)).unwrap();
            reader.link.SetIconLocation(&file, -4).unwrap();
            reader
                .file
                .Save(&HSTRING::from(lnk.as_path()), true)
                .unwrap();
        }
        let mut save = || {
            let png = dir.join("lnk.png");
            reader.save_icon(&lnk, Path::new(&target), &png).unwrap();
            std::fs::read(&png).unwrap()
        };
        assert!(save() == folder);
        // One that is gone leaves the target's.
        // SAFETY: as above.
        unsafe {
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            link.SetPath(&HSTRING::from(&target)).unwrap();
            link.SetIconLocation(&HSTRING::from(dir.join("gone.ico").as_path()), 0)
                .unwrap();
            let file: IPersistFile = link.cast().unwrap();
            file.Save(&HSTRING::from(lnk.as_path()), true).unwrap();
        }
        assert!(save() == bytes);
        drop(reader);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
