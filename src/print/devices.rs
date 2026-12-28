//! The printers of this computer and what they can do.

use super::PrintError;
use std::ptr::null_mut;
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::{DM_COLOR, DMCOLOR_COLOR};
use windows::Win32::Graphics::Printing::{
    ClosePrinter, EnumPrintersW, GetDefaultPrinterW, GetPrinterW, OpenPrinterW, PRINTER_ATTRIBUTE_WORK_OFFLINE, PRINTER_ENUM_CONNECTIONS, PRINTER_ENUM_LOCAL,
    PRINTER_HANDLE, PRINTER_INFO_5W, PRINTER_INFO_6, PRINTER_STATUS_OFFLINE,
};
use windows::Win32::Storage::Xps::{
    DC_BINNAMES, DC_BINS, DC_COLLATE, DC_COLORDEVICE, DC_COPIES, DC_DUPLEX, DC_MEDIATYPENAMES, DC_MEDIATYPES, DC_PAPERNAMES, DC_PAPERS, DC_PAPERSIZE,
    DeviceCapabilitiesW, PRINTER_DEVICE_CAPABILITIES,
};
use windows::core::{HSTRING, PCWSTR, PWSTR};

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Printer {
    pub name: String,
    /// The one Windows prefers.
    pub is_default: bool,
    /// It cannot be reached now; jobs wait in its queue.
    pub offline: bool,
}

/// A size of paper, upright, in millimetres.
#[derive(Clone, PartialEq, Debug)]
pub struct PaperSize {
    pub id: i16,
    pub name: String,
    pub w: f32,
    pub h: f32,
}

/// A tray or a kind of paper, by the number and the name its printer gives it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Kind {
    pub id: u32,
    pub name: String,
}

/// What a printer can do, and what it does if nothing is said.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Caps {
    pub papers: Vec<PaperSize>,
    pub trays: Vec<Kind>,
    pub media: Vec<Kind>,
    pub colour: bool,
    pub duplex: bool,
    pub max_copies: u32,
    pub collate: bool,
    /// What it uses unless told otherwise.
    pub paper: Option<i16>,
    pub tray: Option<i16>,
    pub medium: Option<u32>,
}

/// An open printer.
pub(super) struct Handle(pub PRINTER_HANDLE);

impl Handle {
    pub fn open(name: &str) -> Result<Handle, PrintError> {
        let mut handle = PRINTER_HANDLE::default();
        unsafe { OpenPrinterW(&HSTRING::from(name), &mut handle, None) }.map_err(|e| PrintError::Printer(e.message()))?;
        Ok(Handle(handle))
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { ClosePrinter(self.0) };
    }
}

/// All printers, sorted by name.
pub fn list() -> Vec<Printer> {
    let preferred = default_name();
    let (mut size, mut count) = (0, 0);
    let which = PRINTER_ENUM_LOCAL | PRINTER_ENUM_CONNECTIONS;
    let _ = unsafe { EnumPrintersW(which, PCWSTR::null(), 5, None, &mut size, &mut count) };
    let mut buffer = Aligned::new(size as usize);
    if unsafe { EnumPrintersW(which, PCWSTR::null(), 5, Some(buffer.bytes()), &mut size, &mut count) }.is_err() {
        return Vec::new();
    }
    let found = unsafe { std::slice::from_raw_parts(buffer.0.as_ptr().cast::<PRINTER_INFO_5W>(), count as usize) };
    let mut printers: Vec<Printer> = found
        .iter()
        .filter_map(|p| {
            let name = unsafe { p.pPrinterName.to_string() }.ok()?;
            let offline = p.Attributes & PRINTER_ATTRIBUTE_WORK_OFFLINE != 0 || is_offline(&name);
            Some(Printer { is_default: preferred.as_deref() == Some(&name), offline, name })
        })
        .collect();
    printers.sort_by_key(|p| p.name.to_lowercase());
    printers
}

pub(super) fn default_name() -> Option<String> {
    let mut size = 0;
    let _ = unsafe { GetDefaultPrinterW(None, &mut size) };
    let mut name = vec![0u16; size as usize];
    unsafe { GetDefaultPrinterW(Some(PWSTR(name.as_mut_ptr())), &mut size) }.as_bool().then(|| text(&name))
}

fn is_offline(name: &str) -> bool {
    let Ok(printer) = Handle::open(name) else { return true };
    let mut info = Aligned::new(size_of::<PRINTER_INFO_6>());
    let mut size = 0;
    unsafe { GetPrinterW(printer.0, 6, Some(info.bytes()), &mut size) }.is_ok()
        && unsafe { &*info.0.as_ptr().cast::<PRINTER_INFO_6>() }.dwStatus & PRINTER_STATUS_OFFLINE != 0
}

/// Bytes at an address that suits any structure of Windows.
pub(super) struct Aligned(pub Vec<u64>);

impl Aligned {
    pub fn new(size: usize) -> Aligned {
        Aligned(vec![0; size.div_ceil(8)])
    }

    pub fn bytes(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.0.as_mut_ptr().cast(), self.0.len() * 8) }
    }
}

/// UTF-16 up to the first zero.
fn text(chars: &[u16]) -> String {
    let end = chars.iter().position(|&c| c == 0).unwrap_or(chars.len());
    String::from_utf16_lossy(&chars[..end]).trim().to_string()
}

pub fn capabilities(printer: &str) -> Result<Caps, PrintError> {
    let preferred;
    let printer = if printer.is_empty() {
        preferred = default_name().ok_or_else(PrintError::last)?;
        &preferred
    } else {
        printer
    };
    let own = super::devmode::DevMode::of(printer)?;
    let name = HSTRING::from(printer);
    let papers: Vec<u16> = all(&name, DC_PAPERS);
    let paper_names: Vec<[u16; 64]> = all(&name, DC_PAPERNAMES);
    let sizes: Vec<POINT> = all(&name, DC_PAPERSIZE);
    let papers = papers.iter().zip(&paper_names).zip(&sizes).map(|((id, name), size)| PaperSize {
        id: *id as i16,
        name: text(name),
        w: size.x.min(size.y) as f32 / 10.0,
        h: size.x.max(size.y) as f32 / 10.0,
    });
    let named = |ids: Vec<u32>, names: Vec<String>| -> Vec<Kind> {
        ids.into_iter().zip(names).filter(|(_, name)| !name.is_empty()).map(|(id, name)| Kind { id, name }).collect()
    };
    let bins = all::<u16>(&name, DC_BINS).into_iter().map(u32::from).collect();
    let bin_names = all::<[u16; 24]>(&name, DC_BINNAMES).iter().map(|n| text(n)).collect();
    let media_names = all::<[u16; 64]>(&name, DC_MEDIATYPENAMES).iter().map(|n| text(n)).collect();
    Ok(Caps {
        papers: papers.filter(|p| p.w > 0.0 && !p.name.is_empty()).collect(),
        trays: named(bins, bin_names),
        media: named(all(&name, DC_MEDIATYPES), media_names),
        colour: number(&name, DC_COLORDEVICE) == 1 || own.has(DM_COLOR) && own.get().dmColor == DMCOLOR_COLOR,
        paper: own.paper(),
        tray: own.tray(),
        medium: own.medium(),
        ..copying(printer)
    })
}

/// Only what a printer does about copies by itself. All [`capabilities`] take much longer.
pub(super) fn copying(printer: &str) -> Caps {
    let name = HSTRING::from(if printer.is_empty() { default_name().unwrap_or_default() } else { printer.into() });
    Caps { duplex: number(&name, DC_DUPLEX) == 1, max_copies: number(&name, DC_COPIES).max(1), collate: number(&name, DC_COLLATE) == 1, ..Default::default() }
}

fn number(printer: &HSTRING, what: PRINTER_DEVICE_CAPABILITIES) -> u32 {
    (unsafe { DeviceCapabilitiesW(printer, PCWSTR::null(), what, None, None) }).max(0) as u32
}

/// Everything a driver has to say about one of its capabilities.
fn all<T: Copy>(printer: &HSTRING, what: PRINTER_DEVICE_CAPABILITIES) -> Vec<T> {
    let ask = |to: *mut T| unsafe { DeviceCapabilitiesW(printer, PCWSTR::null(), what, (!to.is_null()).then_some(PWSTR(to.cast())), None) };
    let count = ask(null_mut()).max(0) as usize;
    let mut found: Vec<T> = Vec::with_capacity(count);
    if count > 0 && ask(found.as_mut_ptr()) == count as i32 {
        // The driver has filled in all of them.
        unsafe { found.set_len(count) };
    }
    found
}
