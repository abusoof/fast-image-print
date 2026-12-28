//! Pasting from the real clipboard of Windows. The test has one of its own, so that whatever the
//! user has copied stays as it is.

use fast_image_print::decode::{Source, decode};
use fast_image_print::shell::paste;
use std::os::windows::ffi::OsStrExt;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::{CF_DIB, CF_HDROP, CF_UNICODETEXT, CLIPBOARD_FORMAT};
use windows::Win32::System::StationsAndDesktops::{CreateDesktopW, CreateWindowStationW, DESKTOP_CONTROL_FLAGS, SetProcessWindowStation, SetThreadDesktop};
use windows::core::{PCWSTR, w};

const ALL: u32 = 0x1000_0000;

/// Every window station of Windows has a clipboard of its own.
fn own_clipboard() {
    unsafe {
        let station = CreateWindowStationW(PCWSTR::null(), 0, ALL, None).unwrap();
        SetProcessWindowStation(station).unwrap();
        let desktop = CreateDesktopW(w!("test"), PCWSTR::null(), None, DESKTOP_CONTROL_FLAGS(0), ALL, None).unwrap();
        SetThreadDesktop(desktop).unwrap();
    }
}

fn copy(kind: CLIPBOARD_FORMAT, bytes: &[u8]) {
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).unwrap();
        GlobalLock(memory).cast::<u8>().copy_from(bytes.as_ptr(), bytes.len());
        let _ = GlobalUnlock(memory);
        OpenClipboard(None).unwrap();
        EmptyClipboard().unwrap();
        SetClipboardData(kind.0 as u32, Some(HANDLE(memory.0))).unwrap();
        CloseClipboard().unwrap();
    }
}

#[test]
fn copied_files_and_pictures_are_pasted() {
    own_clipboard();
    assert!(paste().is_empty(), "nothing was copied");
    copy(CF_UNICODETEXT, b"t\0e\0x\0t\0\0\0");
    assert!(paste().is_empty(), "a text is no photo");

    // A screenshot: two pixels, red and blue, in the order blue, green, red, nothing.
    let head = [40u32, 2, 1, 1 | 32 << 16, 0, 8, 0, 0, 0, 0];
    let mut picture: Vec<u8> = head.iter().flat_map(|n| n.to_le_bytes()).collect();
    picture.extend([0, 0, 255, 0, 255, 0, 0, 0]);
    copy(CF_DIB, &picture);
    let pasted = paste();
    assert!(matches!(pasted[..], [Source::Memory(_)]));
    let picture = decode(&pasted[0], usize::MAX).unwrap().raster;
    assert_eq!((picture.w, picture.h, &picture.px[..]), (2, 1, &[255, 0, 0, 0, 0, 255][..]));

    // Files that were copied in Explorer, one of them no photo.
    let folder = std::env::temp_dir().join(format!("fip clipboard {}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let files = ["صورة 10.jpg", "صورة 2.jpg", "note.txt"].map(|name| folder.join(name));
    files.iter().for_each(|file| std::fs::write(file, b"-").unwrap());
    // Where the names begin, where they were dropped (4 bytes each), not from a window's frame, wide letters.
    let mut list: Vec<u8> = [20u32, 0, 0, 0, 1].iter().flat_map(|n| n.to_le_bytes()).collect();
    for file in &files {
        list.extend(file.as_os_str().encode_wide().chain([0]).flat_map(u16::to_le_bytes));
    }
    list.extend([0, 0]);
    copy(CF_HDROP, &list);
    let pasted: Vec<_> = paste().into_iter().filter_map(|s| if let Source::File(file) = s { Some(file) } else { None }).collect();
    std::fs::remove_dir_all(&folder).unwrap();
    assert_eq!(pasted, [files[1].clone(), files[0].clone()]);
}
