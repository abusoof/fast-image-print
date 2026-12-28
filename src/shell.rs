//! What Windows does for the program: choosing files and opening them, the clipboard, the order of names.

use crate::decode::{EXTENSIONS, Source, is_image_path, open};
use std::ffi::OsString;
use std::ops::Deref;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use windows::Win32::Foundation::{HGLOBAL, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Globalization::{GetUserDefaultLCID, GetUserDefaultUILanguage, LCMAP_SORTKEY, LCMapStringEx, NORM_IGNORECASE, SORT_DIGITSASNUMBERS};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{CF_DIB, CF_HDROP};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForMonitor, GetDpiForWindow, GetSystemMetricsForDpi, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::GetKeyboardLayoutList;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    DragQueryFileW, FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT, FOS_PICKFOLDERS, FOS_STRICTFILETYPES, FileOpenDialog,
    FileSaveDialog, HDROP, IFileDialog, IFileOpenDialog, IFileSaveDialog, IShellItem, SIGDN_FILESYSPATH, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_DEFAULTCOLOR, LoadImageW, MB_ICONERROR, MessageBoxW, SM_CXICON, SM_CXSMICON, SW_SHOWNORMAL,
    SendMessageW, WINDOW_EX_STYLE, WM_SETICON, WS_OVERLAPPEDWINDOW,
};
use windows::core::{GUID, HSTRING, Interface, PCWSTR, PWSTR, Result, w};

/// Lets the user choose pictures, sorted by name. `owner` is the window that asks, `kind` what the
/// dialog calls the files. Waits for the user, so it belongs on a thread of its own.
pub fn pick_images(owner: isize, kind: &str) -> Vec<PathBuf> {
    let (kind, all) = (HSTRING::from(kind), HSTRING::from(EXTENSIONS.map(|e| format!("*.{e}")).join(";")));
    let types = [COMDLG_FILTERSPEC { pszName: PCWSTR(kind.as_ptr()), pszSpec: PCWSTR(all.as_ptr()) }];
    let chosen = choose(owner, |dialog| unsafe {
        dialog.SetFileTypes(&types)?;
        dialog.SetOptions(dialog.GetOptions()? | FOS_ALLOWMULTISELECT | FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM)
    });
    expand(&chosen.unwrap_or_default())
}

/// The pictures of a folder that the user chooses; nothing if no folder was chosen.
pub fn pick_folder(owner: isize) -> Option<Vec<PathBuf>> {
    let chosen = choose(owner, |dialog| unsafe { dialog.SetOptions(dialog.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM) });
    chosen.ok().filter(|c| !c.is_empty()).map(|c| expand(&c))
}

/// Lets the user choose where a new file goes and what it is called, first `name`. `ending` is that of
/// its kind, without the dot. Nothing if the user thinks better of it.
pub fn pick_name(owner: isize, name: &str, ending: &str) -> Option<PathBuf> {
    let (kind, all, ending) = (HSTRING::from(ending.to_uppercase()), HSTRING::from(format!("*.{ending}")), HSTRING::from(ending));
    let types = [COMDLG_FILTERSPEC { pszName: PCWSTR(kind.as_ptr()), pszSpec: PCWSTR(all.as_ptr()) }];
    let prepare = |dialog: &IFileSaveDialog| unsafe {
        dialog.SetFileTypes(&types)?;
        dialog.SetDefaultExtension(&ending)?;
        dialog.SetFileName(&HSTRING::from(name))?;
        dialog.SetOptions(dialog.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_OVERWRITEPROMPT | FOS_STRICTFILETYPES)
    };
    let chosen = ask(&FileSaveDialog, owner, prepare, |dialog| unsafe { path_of(&dialog.GetResult()?) }).ok()?;
    Some(with_ending(chosen, &ending.to_string_lossy()))
}

/// Not every window that asks for a name sees to it that the ending is right.
fn with_ending(path: PathBuf, ending: &str) -> PathBuf {
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case(ending)) {
        return path;
    }
    let mut name = path.into_os_string();
    name.push(format!(".{ending}"));
    name.into()
}

fn choose(owner: isize, prepare: impl FnOnce(&IFileOpenDialog) -> Result<()>) -> Result<Vec<PathBuf>> {
    ask(&FileOpenDialog, owner, prepare, |dialog| unsafe {
        let items = dialog.GetResults()?;
        (0..items.GetCount()?).map(|i| path_of(&items.GetItemAt(i)?)).collect()
    })
}

/// Shows a window of Windows that asks for files, and reads what was chosen there.
fn ask<D, R>(kind: &GUID, owner: isize, prepare: impl FnOnce(&D) -> Result<()>, read: impl FnOnce(&D) -> Result<R>) -> Result<R>
where
    D: Interface + Deref<Target = IFileDialog>,
{
    struct Com;
    impl Drop for Com {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()?;
        let _com = Com;
        let dialog: D = CoCreateInstance(kind, None, CLSCTX_INPROC_SERVER)?;
        prepare(&dialog)?;
        // Not by way of a cast to IModalWindow: what Windows hands out for that ends the program.
        dialog.Show(Some(HWND(owner as _)))?;
        read(&dialog)
    }
}

unsafe fn path_of(item: &IShellItem) -> Result<PathBuf> {
    unsafe {
        let name: PWSTR = item.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = OsString::from_wide(name.as_wide());
        CoTaskMemFree(Some(name.0.cast()));
        Ok(path.into())
    }
}

/// Opens a file or a folder with the program the user has for it. If there is none for a file, its
/// folder is opened.
pub fn show(path: &Path) {
    let open = |path: &Path| unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(path), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
    // Numbers up to 32 are errors.
    if open(path).0 as usize <= 32
        && let Some(folder) = path.parent()
    {
        open(folder);
    }
}

/// The date as it stands well in the name of a file: names in order are in the order of time.
pub fn today() -> String {
    let now = unsafe { GetLocalTime() };
    format!("{:04}-{:02}-{:02}", now.wYear, now.wMonth, now.wDay)
}

/// All pictures among the files and inside the folders, sorted the way Explorer does.
pub fn expand(paths: &[PathBuf]) -> Vec<PathBuf> {
    fn gather(folder: &Path, found: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            // Links are left alone: they could lead round in circles.
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => gather(&entry.path(), found),
                Ok(kind) if kind.is_file() && is_image_path(&entry.path()) => found.push(entry.path()),
                _ => {}
            }
        }
    }
    let mut found = Vec::new();
    for path in paths {
        if path.is_dir() {
            gather(path, &mut found);
        } else if path.is_file() && is_image_path(path) {
            found.push(path.clone());
        }
    }
    found.sort_by_cached_key(|path| (sort_key(path), path.clone()));
    found.dedup();
    found
}

/// Bytes that sort like the names in Explorer: 2 before 10, large and small letters alike.
pub(crate) fn sort_key(path: &Path) -> Vec<u8> {
    let name: Vec<u16> = path.as_os_str().encode_wide().collect();
    let how = LCMAP_SORTKEY | NORM_IGNORECASE.0 | SORT_DIGITSASNUMBERS.0;
    let map = |to: Option<&mut [u16]>| unsafe { LCMapStringEx(PCWSTR::null(), how, &name, to, None, None, LPARAM(0)) };
    let size = map(None).max(0) as usize;
    // For this purpose the function writes bytes, and counts in them.
    let mut key = vec![0u16; size];
    map(Some(&mut key));
    key.into_iter().flat_map(u16::to_le_bytes).take(size).collect()
}

/// The files or the picture that were copied last.
pub fn paste() -> Vec<Source> {
    struct Clipboard;
    impl Drop for Clipboard {
        fn drop(&mut self) {
            let _ = unsafe { CloseClipboard() };
        }
    }
    if unsafe { OpenClipboard(None) }.is_err() {
        return Vec::new();
    }
    let _clipboard = Clipboard;
    if let Ok(files) = unsafe { GetClipboardData(CF_HDROP.0 as u32) } {
        let files = HDROP(files.0);
        let count = unsafe { DragQueryFileW(files, u32::MAX, None) };
        let path = |i: u32| {
            let mut name = vec![0u16; unsafe { DragQueryFileW(files, i, None) } as usize + 1];
            let length = unsafe { DragQueryFileW(files, i, Some(&mut name)) } as usize;
            PathBuf::from(OsString::from_wide(&name[..length]))
        };
        let paths: Vec<PathBuf> = (0..count).map(path).collect();
        return expand(&paths).into_iter().map(Source::File).collect();
    }
    let Ok(data) = (unsafe { GetClipboardData(CF_DIB.0 as u32) }) else { return Vec::new() };
    let memory = HGLOBAL(data.0);
    let start = unsafe { GlobalLock(memory) };
    if start.is_null() {
        return Vec::new();
    }
    let file = bitmap_file(unsafe { std::slice::from_raw_parts(start.cast(), GlobalSize(memory)) });
    let _ = unsafe { GlobalUnlock(memory) };
    let picture = file.and_then(|f| open(&f, usize::MAX).ok());
    picture.into_iter().map(|p| Source::Memory(Arc::new(p.raster))).collect()
}

/// A picture from the clipboard as the bytes of a bitmap file: Windows leaves out the head of the file.
fn bitmap_file(dib: &[u8]) -> Option<Vec<u8>> {
    let number = |at: usize| dib.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize);
    let (head, bits, compression, colours) = (number(0)?, number(12)? >> 16, number(16)?, number(32)?);
    if !(40..=124).contains(&head) || ![1, 4, 8, 16, 24, 32].contains(&bits) || colours > 256 {
        return None;
    }
    // Between the head and the pixels: where to find the colours in a pixel, and a table of colours.
    let masks = if head == 40 && compression == 3 { 12 } else { 0 };
    let table = if bits <= 8 && colours == 0 { 1 << bits } else { colours } * 4;
    let pixels = 14 + head + masks + table;
    let mut file = b"BM".to_vec();
    for v in [14 + dib.len(), 0, pixels] {
        file.extend((v as u32).to_le_bytes());
    }
    file.extend(dib);
    (pixels < file.len()).then_some(file)
}

/// Where a new window goes: the middle of the screen the user points at, and there it is made smaller
/// if the taskbar leaves too little room. `size` is its inside in units of 1/96 inch; what comes back
/// is its corner and its inside in pixels.
pub fn middle_of_screen(size: (f32, f32)) -> Option<([i32; 2], [i32; 2])> {
    let (mut mouse, mut frame) = (POINT::default(), RECT::default());
    let mut screen = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let (mut dpi, mut down) = (0, 0);
    unsafe {
        let _ = GetCursorPos(&mut mouse);
        let monitor = MonitorFromPoint(mouse, MONITOR_DEFAULTTONEAREST);
        GetMonitorInfoW(monitor, &mut screen).ok().ok()?;
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut down).ok()?;
        AdjustWindowRectExForDpi(&mut frame, WS_OVERLAPPEDWINDOW, false, WINDOW_EX_STYLE(0), dpi).ok()?;
    }
    let pixels = |units: f32| (units * dpi as f32 / 96.0).round() as i32;
    Some(middle([pixels(size.0), pixels(size.1)], screen.rcWork, frame))
}

/// The corner and the inner size of a window in the middle of `area`. `frame` is what Windows draws
/// around the inside.
fn middle(size: [i32; 2], area: RECT, frame: RECT) -> ([i32; 2], [i32; 2]) {
    let fit = |inside: i32, from: i32, to: i32, around: i32| {
        let inside = inside.min(to - from - around).max(1);
        (from + (to - from - inside - around).max(0) / 2, inside)
    };
    let (x, w) = fit(size[0], area.left, area.right, frame.right - frame.left);
    let (y, h) = fit(size[1], area.top, area.bottom, frame.bottom - frame.top);
    ([x, y], [w, h])
}

/// Gives a window the icon that lies in the program file, in the sizes that Windows shows.
pub fn wear_icon(window: isize) {
    let window = HWND(window as _);
    unsafe {
        let Ok(program) = GetModuleHandleW(None) else { return };
        for (kind, metric) in [(ICON_SMALL, SM_CXSMICON), (ICON_BIG, SM_CXICON)] {
            let side = GetSystemMetricsForDpi(metric, GetDpiForWindow(window));
            // Number 1 in app.rc.
            if let Ok(icon) = LoadImageW(Some(program.into()), PCWSTR(1 as _), IMAGE_ICON, side, side, LR_DEFAULTCOLOR) {
                SendMessageW(window, WM_SETICON, Some(WPARAM(kind as usize)), Some(LPARAM(icon.0 as isize)));
            }
        }
    }
}

/// Ends the program at once. The drivers of screens and printers that work inside of it are not asked
/// to clean up first: one that waits for threads that are already gone would keep the program running.
pub fn leave() -> ! {
    let _ = unsafe { TerminateProcess(GetCurrentProcess(), 0) };
    std::process::exit(0)
}

/// Tells why there is no window, when there is none.
pub fn complain(about: &str) {
    unsafe { MessageBoxW(None, &HSTRING::from(about), w!("Fast Image Print"), MB_ICONERROR) };
}

/// Whether the user reads Arabic: it is the language of Windows, of its region or of a keyboard.
pub fn system_is_arabic() -> bool {
    let is_arabic = |language: u32| language & 0x3FF == 1;
    let mut keyboards = [Default::default(); 32];
    let count = unsafe { GetKeyboardLayoutList(Some(&mut keyboards)) }.clamp(0, 32) as usize;
    is_arabic(unsafe { GetUserDefaultUILanguage() } as u32)
        || is_arabic(unsafe { GetUserDefaultLCID() })
        || keyboards[..count].iter().any(|k| is_arabic(k.0 as usize as u32))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(PathBuf);

    impl Folder {
        fn with(name: &str, files: &[&str]) -> Folder {
            let folder = Folder(std::env::temp_dir().join(format!("fast-image-print-{}-{name}", std::process::id())));
            for file in files {
                let file = folder.0.join(file);
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file, "").unwrap();
            }
            folder
        }

        fn names(&self, paths: &[PathBuf]) -> Vec<String> {
            paths.iter().map(|p| p.strip_prefix(&self.0).unwrap().to_string_lossy().replace('\\', "/")).collect()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_window_fits_on_the_screen() {
        let rect = |left, top, right, bottom| RECT { left, top, right, bottom };
        let frame = rect(-8, -31, 8, 8);
        // Below these screens lies a taskbar of 48.
        assert_eq!(middle([1120, 740], rect(0, 0, 1920, 1032), frame), ([392, 126], [1120, 740]));
        assert_eq!(middle([1120, 740], rect(0, 0, 1366, 720), frame), ([115, 0], [1120, 681]));
        // A screen to the left of the main one, with the taskbar at its top.
        assert_eq!(middle([1120, 740], rect(-1024, 48, 0, 768), frame), ([-1024, 48], [1008, 681]));
        let (_, size) = middle([1120, 740], rect(0, 0, 0, 0), frame);
        assert_eq!(size, [1, 1]);
        let (at, size) = middle_of_screen((300.0, 200.0)).unwrap();
        assert!(size[0] >= 300 && size[1] >= 200, "{at:?} {size:?}");
    }

    #[test]
    fn a_file_gets_the_ending_of_its_kind() {
        for (chosen, file) in [("a", "a.pdf"), ("a.pdf", "a.pdf"), ("a.PDF", "a.PDF"), ("a.b", "a.b.pdf"), ("صور 2026-12-22", "صور 2026-12-22.pdf")] {
            assert_eq!(with_ending(PathBuf::from("C:/x.y").join(chosen), "pdf"), PathBuf::from("C:/x.y").join(file));
        }
        let today = today();
        let numbers: Vec<u32> = today.split('-').map(|n| n.parse().unwrap()).collect();
        assert!(today.len() == 10 && numbers[0] >= 2026 && (1..=12).contains(&numbers[1]) && (1..=31).contains(&numbers[2]), "{today}");
    }

    #[test]
    fn natural_order_puts_2_before_10() {
        let folder = Folder::with("order", &["scan 10.jpg", "scan 2.jpg", "Scan 1.JPG", "scan 9.png"]);
        let found = expand(std::slice::from_ref(&folder.0));
        assert_eq!(folder.names(&found), ["Scan 1.JPG", "scan 2.jpg", "scan 9.png", "scan 10.jpg"]);
        let given: Vec<PathBuf> = ["scan 10.jpg", "scan 2.jpg"].map(|f| folder.0.join(f)).into();
        assert_eq!(folder.names(&expand(&given)), ["scan 2.jpg", "scan 10.jpg"]);
    }

    #[test]
    fn expand_ignores_other_files() {
        let files = ["a.jpg", "notes.txt", "b.pdf", "inner/c.heic", "inner/deep/d.webp", "Thumbs.db", "no extension", "~$x.docx"];
        let folder = Folder::with("others", &files);
        assert_eq!(folder.names(&expand(std::slice::from_ref(&folder.0))), ["a.jpg", "inner/c.heic", "inner/deep/d.webp"]);
        assert_eq!(expand(&[folder.0.join("notes.txt"), folder.0.join("gone")]), Vec::<PathBuf>::new());
        // The same picture by itself and in its folder is one picture.
        assert_eq!(expand(&[folder.0.join("a.jpg"), folder.0.clone()]).len(), 3);
    }

    #[test]
    fn a_picture_from_the_clipboard_can_be_opened() {
        // 2 by 2 pixels, bottom row first: red and green, then blue and white.
        let head = |bits: u16, compression: u32| {
            let mut dib = Vec::new();
            for v in [40u32, 2, 2] {
                dib.extend(v.to_le_bytes());
            }
            dib.extend([1u16.to_le_bytes(), bits.to_le_bytes()].concat());
            for v in [compression, 0, 0, 0, 0, 0] {
                dib.extend(v.to_le_bytes());
            }
            dib
        };
        let (red, green, blue, white) = ([0u8, 0, 255], [0u8, 255, 0], [255u8, 0, 0], [255u8; 3]);
        let mut plain = head(24, 0);
        for row in [[red, green], [blue, white]] {
            plain.extend(row.concat());
            plain.extend([0, 0]);
        }
        let mut masked = head(32, 3);
        for mask in [0xFF_0000u32, 0xFF00, 0xFF] {
            masked.extend(mask.to_le_bytes());
        }
        for p in [red, green, blue, white] {
            masked.extend([p[0], p[1], p[2], 0]);
        }
        for dib in [plain, masked] {
            let picture = crate::decode::open(&bitmap_file(&dib).unwrap(), 9).unwrap().raster;
            assert_eq!((picture.w, picture.h), (2, 2));
            assert_eq!([picture.get(0, 0), picture.get(1, 0), picture.get(0, 1), picture.get(1, 1)], [[0, 0, 255], [255; 3], [255, 0, 0], [0, 255, 0]]);
        }
        assert_eq!(bitmap_file(&[1, 2, 3]), None);
        assert_eq!(bitmap_file(&[255; 60]), None);
    }
}
