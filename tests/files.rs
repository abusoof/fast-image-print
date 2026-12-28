//! Choosing files in the windows of Windows itself. A file manager may have put windows of its own in
//! their place on this computer, and other computers do not have those. Nothing is seen of it: the
//! windows open on a desktop that is not on the screen.

use fast_image_print::shell::{pick_folder, pick_images, pick_name};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::ApplicationInstallationAndServicing::{ACTCTXW, ActivateActCtx, CreateActCtxW};
use windows::Win32::System::StationsAndDesktops::{CreateDesktopW, DESKTOP_CONTROL_FLAGS, EnumDesktopWindows, HDESK, SetThreadDesktop};
use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, EnumChildWindows, GetClassNameW, IDCANCEL, IDOK, IsWindowVisible, MSG, PM_REMOVE, PeekMessageW,
    PostMessageW, RegisterClassW, SendMessageW, WINDOW_EX_STYLE, WM_COMMAND, WM_GETTEXT, WNDCLASSW, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};
use windows::core::{BOOL, HSTRING, PCWSTR, w};

/// What the program tells Windows about itself, and that these two classes are the ones of Windows,
/// whatever has been registered for them.
const MANIFEST: &str = include_str!("../assets/app.manifest");
const CLASSES: &str = r#"<file name="comdlg32.dll" loadFrom="%windir%\system32\comdlg32.dll">
    <comClass clsid="{DC1C5A9C-E88A-4DDE-A5A1-60F82A20AEF7}" threadingModel="Apartment"/>
    <comClass clsid="{C0B4E2F3-BA21-4773-8DBA-335EC946EB8B}" threadingModel="Apartment"/>
  </file>
  <trustInfo"#;

/// Files for one test, gone when it ends.
struct Folder(PathBuf);

impl Folder {
    fn with(name: &str, files: &[&str]) -> Folder {
        let folder = std::env::temp_dir().join(format!("fip files {} {name}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        // Windows answers with long paths, also where the temporary folder is known by a short one.
        let folder = std::fs::canonicalize(folder).unwrap();
        let folder = Folder(folder.to_str().unwrap().trim_start_matches(r"\\?\").into());
        files.iter().for_each(|file| std::fs::write(folder.0.join(file), b"-").unwrap());
        folder
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// From now on this thread gets the file windows of Windows.
fn plain_windows(folder: &Path) {
    let file = folder.join("test.manifest");
    std::fs::write(&file, MANIFEST.replacen("<trustInfo", CLASSES, 1)).unwrap();
    let file = HSTRING::from(file.as_path());
    let context = ACTCTXW { cbSize: size_of::<ACTCTXW>() as u32, lpSource: PCWSTR(file.as_ptr()), ..Default::default() };
    unsafe { ActivateActCtx(Some(CreateActCtxW(&context).unwrap()), &mut 0).unwrap() };
}

unsafe extern "system" fn first(window: HWND, found: LPARAM) -> BOOL {
    let (kind, at) = unsafe { &mut *(found.0 as *mut (&str, HWND)) };
    let mut name = [0; 20];
    let length = unsafe { GetClassNameW(window, &mut name) } as usize;
    let is_it = String::from_utf16_lossy(&name[..length]) == *kind && unsafe { IsWindowVisible(window) }.as_bool();
    if is_it {
        *at = window;
    }
    (!is_it).into()
}

/// The file window on this desktop.
fn dialog(desktop: HDESK) -> Option<HWND> {
    let mut found = ("#32770", HWND::default());
    let _ = unsafe { EnumDesktopWindows(Some(desktop), Some(first), LPARAM(&raw mut found as isize)) };
    (!found.1.is_invalid()).then_some(found.1)
}

/// Where the name is typed in a file window.
fn field(dialog: HWND) -> Option<HWND> {
    let mut found = ("Edit", HWND::default());
    let _ = unsafe { EnumChildWindows(Some(dialog), Some(first), LPARAM(&raw mut found as isize)) };
    (!found.1.is_invalid()).then_some(found.1)
}

fn text(field: HWND) -> String {
    let mut text = [0u16; 600];
    let length = unsafe { SendMessageW(field, WM_GETTEXT, Some(WPARAM(text.len())), Some(LPARAM(text.as_mut_ptr() as isize))) };
    String::from_utf16_lossy(&text[..length.0 as usize])
}

/// Puts text in the place of what stands there, like somebody who pastes it. The window for a new
/// name takes no notice of text that is merely set.
fn paste(field: HWND, text: &str) {
    const EM_SETSEL: u32 = 0xB1;
    const EM_REPLACESEL: u32 = 0xC2;
    let text = HSTRING::from(text);
    unsafe {
        SendMessageW(field, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
        SendMessageW(field, EM_REPLACESEL, Some(WPARAM(1)), Some(LPARAM(text.as_ptr() as isize)));
    }
}

/// How long a window has to be quiet before something is typed or pressed.
const SETTLED: Duration = Duration::from_secs(1);

unsafe extern "system" fn owner(window: HWND, message: u32, a: WPARAM, b: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(window, message, a, b) }
}

/// Lets `choose` open its window on a thread of its own, as the program does. There this name is
/// typed and the button pressed, or the window is cancelled. What stood in the field before comes
/// back, and what was chosen.
fn answer<R: Send + 'static>(folder: &Folder, typed: Option<String>, choose: impl FnOnce(isize) -> R + Send + 'static) -> (String, R) {
    let folder = folder.0.clone();
    // A thread moves to another desktop only as long as it has no window.
    std::thread::spawn(move || unsafe { work(folder, typed, choose) }).join().unwrap()
}

unsafe fn work<R: Send + 'static>(folder: PathBuf, typed: Option<String>, choose: impl FnOnce(isize) -> R + Send + 'static) -> (String, R) {
    unsafe {
        let title = HSTRING::from(folder.file_name().unwrap());
        let desktop = CreateDesktopW(&title, PCWSTR::null(), None, DESKTOP_CONTROL_FLAGS(0), 0x1000_0000, None).unwrap();
        SetThreadDesktop(desktop).unwrap();
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(owner), lpszClassName: w!("fip files"), ..Default::default() });
        let style = WS_OVERLAPPEDWINDOW | WS_VISIBLE;
        let window = CreateWindowExW(WINDOW_EX_STYLE(0), w!("fip files"), &title, style, 40, 40, 900, 560, None, None, None, None).unwrap();

        let (owner, place) = (window.0 as isize, desktop.0 as isize);
        let choosing = std::thread::spawn(move || {
            SetThreadDesktop(HDESK(place as _)).unwrap();
            plain_windows(&folder);
            choose(owner)
        });
        let (start, mut before, mut pressed) = (Instant::now(), None, false);
        let (mut shown, mut since) = (None, start);
        while !choosing.is_finished() {
            assert!(start.elapsed() < Duration::from_secs(60), "the window is still open, or never came: {:?}", dialog(desktop));
            let mut message = MSG::default();
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&message);
            }
            if let Some(dialog) = dialog(desktop)
                && let Some(field) = field(dialog)
            {
                let there = Some(text(field));
                if there != shown {
                    (shown, since) = (there, Instant::now());
                } else if since.elapsed() > SETTLED {
                    // Afterwards it may be ready before the other window is gone.
                    assert!(pressed || !IsWindowEnabled(window).as_bool(), "the window of the program waits meanwhile");
                    before = before.or(shown.clone());
                    if let Some(typed) = typed.as_ref().filter(|typed| !pressed && shown.as_ref() != Some(*typed)) {
                        paste(field, typed);
                    } else {
                        // A folder that was typed is only opened by the first press, and chosen by the second.
                        let button = if typed.is_some() { IDOK } else { IDCANCEL };
                        PostMessageW(Some(dialog), WM_COMMAND, WPARAM(button.0 as usize), LPARAM(0)).unwrap();
                        (pressed, since) = (true, Instant::now());
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        (before.expect("no window appeared"), choosing.join().unwrap())
    }
}

#[test]
fn several_photos_are_chosen() {
    let folder = Folder::with("photos", &["صورة 10.jpg", "صورة 2.jpg", "note.txt"]);
    let files = ["صورة 10.jpg", "صورة 2.jpg"].map(|name| folder.0.join(name));
    let typed = files.iter().map(|file| format!("\"{}\"", file.display())).collect::<Vec<_>>().join(" ");
    let (_, chosen) = answer(&folder, Some(typed), |owner| pick_images(owner, "الصور"));
    assert_eq!(chosen, [files[1].clone(), files[0].clone()]);
}

#[test]
fn a_folder_is_chosen() {
    let folder = Folder::with("folder", &["b.png", "a.jpg", "note.txt"]);
    let (_, chosen) = answer(&folder, Some(folder.0.display().to_string()), pick_folder);
    assert_eq!(chosen, Some(["a.jpg", "b.png"].map(|name| folder.0.join(name)).into()));
}

#[test]
fn a_name_is_given_to_a_new_file() {
    let folder = Folder::with("name", &[]);
    let (before, chosen) = answer(&folder, Some(folder.0.join("ملف").display().to_string()), |owner| pick_name(owner, "صور 1", "pdf"));
    assert!(before.starts_with("صور 1"), "{before:?} is suggested");
    assert_eq!(chosen, Some(folder.0.join("ملف.pdf")));
}

#[test]
fn whoever_cancels_chooses_nothing() {
    let folder = Folder::with("cancelled", &[]);
    assert_eq!(answer(&folder, None, |owner| pick_images(owner, "Photos")).1, Vec::<PathBuf>::new());
    assert_eq!(answer(&folder, None, pick_folder).1, None);
    assert_eq!(answer(&folder, None, |owner| pick_name(owner, "a", "pdf")).1, None);
}
