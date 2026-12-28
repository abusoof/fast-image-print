//! The settings of a printer in the form its driver understands.

use super::devices::{Aligned, Handle, default_name};
use super::{OwnSettings, PrintError, PrintOptions, Quality, Sides};
use crate::layout::Orient;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Printing::DocumentPropertiesW;
use windows::core::HSTRING;

pub(super) struct DevMode {
    pub printer: String,
    data: Aligned,
}

impl DevMode {
    /// What a printer does if nothing is said. An empty name stands for the preferred one.
    pub fn of(printer: &str) -> Result<DevMode, PrintError> {
        let printer = if printer.is_empty() { default_name().ok_or_else(PrintError::last)? } else { printer.to_string() };
        let handle = Handle::open(&printer)?;
        let name = HSTRING::from(&printer);
        let size = unsafe { DocumentPropertiesW(None, handle.0, &name, None, None, 0) };
        if size < size_of::<DEVMODEW>() as i32 {
            return Err(PrintError::last());
        }
        let mut data = Aligned::new(size as usize);
        let to = data.0.as_mut_ptr().cast();
        if unsafe { DocumentPropertiesW(None, handle.0, &name, Some(to), None, DM_OUT_BUFFER.0) } != 1 {
            return Err(PrintError::last());
        }
        Ok(DevMode { printer, data })
    }

    pub fn get(&self) -> &DEVMODEW {
        unsafe { &*self.data.0.as_ptr().cast() }
    }

    fn get_mut(&mut self) -> &mut DEVMODEW {
        unsafe { &mut *self.data.0.as_mut_ptr().cast() }
    }

    pub fn has(&self, field: DEVMODE_FIELD_FLAGS) -> bool {
        self.get().dmFields.0 & field.0 != 0
    }

    /// The part all printers have in common.
    fn page(&self) -> &DEVMODEW_0_0 {
        unsafe { &self.get().Anonymous1.Anonymous1 }
    }

    pub fn paper(&self) -> Option<i16> {
        self.has(DM_PAPERSIZE).then(|| self.page().dmPaperSize)
    }

    pub fn tray(&self) -> Option<i16> {
        self.has(DM_DEFAULTSOURCE).then(|| self.page().dmDefaultSource)
    }

    pub fn medium(&self) -> Option<u32> {
        self.has(DM_MEDIATYPE).then(|| self.get().dmMediaType)
    }

    /// The settings of a print job.
    pub fn build(options: &PrintOptions, copies: u32) -> Result<DevMode, PrintError> {
        let mut mode = DevMode::of(&options.printer)?;
        if let Some(own) = options.own.as_ref().filter(|own| own.printer == mode.printer) {
            mode.restore(&own.settings);
        }
        let dev = mode.get_mut();
        // The pictures are turned, never the sheet: so both sides of the paper and all printers agree
        // about what is up.
        let page = unsafe { &mut dev.Anonymous1.Anonymous1 };
        page.dmOrientation = DMORIENT_PORTRAIT as i16;
        page.dmCopies = copies.clamp(1, 9999) as i16;
        let mut set = DM_ORIENTATION.0 | DM_COPIES.0 | DM_COLOR.0 | DM_COLLATE.0 | DM_DUPLEX.0;
        if let Some(paper) = options.paper {
            page.dmPaperSize = paper;
            set |= DM_PAPERSIZE.0;
            dev.dmFields.0 &= !(DM_FORMNAME.0 | DM_PAPERLENGTH.0 | DM_PAPERWIDTH.0);
        }
        if let Some(tray) = options.tray {
            page.dmDefaultSource = tray;
            set |= DM_DEFAULTSOURCE.0;
        }
        // Normal is what the printer does by itself.
        if options.quality != Quality::Normal {
            page.dmPrintQuality = if options.quality == Quality::Draft { DMRES_DRAFT } else { DMRES_HIGH } as i16;
            set |= DM_PRINTQUALITY.0;
            dev.dmFields.0 &= !DM_YRESOLUTION.0;
        }
        if let Some(medium) = options.media {
            dev.dmMediaType = medium;
            set |= DM_MEDIATYPE.0;
        }
        dev.dmColor = if options.colour { DMCOLOR_COLOR } else { DMCOLOR_MONOCHROME };
        dev.dmCollate = if options.collate { DMCOLLATE_TRUE } else { DMCOLLATE_FALSE };
        dev.dmDuplex = match options.sides {
            Sides::One => DMDUP_SIMPLEX,
            Sides::LongEdge => DMDUP_VERTICAL,
            Sides::ShortEdge => DMDUP_HORIZONTAL,
        };
        dev.dmFields.0 |= set;
        mode.settle(None)?;
        Ok(mode)
    }

    /// Takes over settings that were saved, if they still suit the driver.
    fn restore(&mut self, saved: &[u8]) {
        let (own, bytes) = (*self.get(), self.data.bytes());
        // The fields that say which driver wrote the settings, and how long they are.
        let head = std::mem::offset_of!(DEVMODEW, dmSpecVersion)..std::mem::offset_of!(DEVMODEW, dmFields);
        let long = own.dmSize as usize + own.dmDriverExtra as usize;
        if saved.len() == long && long <= bytes.len() && saved[head.clone()] == bytes[head] {
            bytes[..long].copy_from_slice(saved);
        }
    }

    /// The settings as bytes, to be saved.
    fn bytes(&mut self) -> Vec<u8> {
        let long = self.get().dmSize as usize + self.get().dmDriverExtra as usize;
        let bytes = self.data.bytes();
        bytes[..long.min(bytes.len())].to_vec()
    }

    /// Lets the driver look over the settings, in its own window if `owner` is given. Whether they
    /// were accepted.
    fn settle(&mut self, owner: Option<HWND>) -> Result<bool, PrintError> {
        let handle = Handle::open(&self.printer)?;
        let name = HSTRING::from(&self.printer);
        let mut settled = Aligned::new(self.data.0.len() * 8);
        let how = DM_IN_BUFFER.0 | DM_OUT_BUFFER.0 | if owner.is_some() { DM_IN_PROMPT.0 } else { 0 };
        let to = settled.0.as_mut_ptr().cast();
        // 1 stands for OK, 2 for Cancel.
        match unsafe { DocumentPropertiesW(owner, handle.0, &name, Some(to), Some(self.get()), how) } {
            1 => self.data = settled,
            2 => return Ok(false),
            _ => return Err(PrintError::last()),
        }
        Ok(true)
    }

    /// Carries what was chosen in the printer's own window over to the options of this program.
    fn tell(&mut self, options: &mut PrintOptions) {
        let (dev, page) = (*self.get(), *self.page());
        options.paper = self.paper().or(options.paper);
        options.tray = self.tray().or(options.tray);
        options.media = self.medium().or(options.media);
        if self.has(DM_COPIES) {
            options.copies = page.dmCopies.max(1) as u32;
        }
        if self.has(DM_COLLATE) {
            options.collate = dev.dmCollate == DMCOLLATE_TRUE;
        }
        if self.has(DM_COLOR) {
            options.colour = dev.dmColor == DMCOLOR_COLOR;
        }
        if self.has(DM_DUPLEX) {
            options.sides = match dev.dmDuplex {
                DMDUP_VERTICAL => Sides::LongEdge,
                DMDUP_HORIZONTAL => Sides::ShortEdge,
                _ => Sides::One,
            };
        }
        if self.has(DM_ORIENTATION) && page.dmOrientation == DMORIENT_LANDSCAPE as i16 {
            options.orient = Orient::Landscape;
        }
        if self.has(DM_PRINTQUALITY) {
            options.quality = match page.dmPrintQuality as i32 {
                DMRES_DRAFT | DMRES_LOW => Quality::Draft,
                DMRES_HIGH => Quality::High,
                _ => options.quality,
            };
        }
        options.own = Some(OwnSettings { printer: self.printer.clone(), settings: self.bytes() });
    }
}

/// Shows the printer's own window of settings and takes over what is chosen there. Whether the user
/// agreed. `owner` is the window it belongs to.
pub fn native_dialog(owner: isize, options: &mut PrintOptions) -> Result<bool, PrintError> {
    let mut mode = DevMode::build(options, options.copies)?;
    let agreed = mode.settle(Some(HWND(owner as _)))?;
    if agreed {
        mode.tell(options);
    }
    Ok(agreed)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs on whatever printers the computer has.
    fn printers() -> Vec<String> {
        super::super::list().into_iter().map(|p| p.name).collect()
    }

    #[test]
    fn options_reach_the_driver_and_come_back() {
        for printer in printers() {
            let Ok(caps) = super::super::capabilities(&printer) else { continue };
            let paper = caps.papers.iter().find(|p| p.id == DMPAPER_A5 as i16).map(|p| p.id).or(caps.paper);
            let sides = if caps.duplex { Sides::ShortEdge } else { Sides::One };
            let wanted = PrintOptions { printer: printer.clone(), paper, sides, colour: !caps.colour, collate: false, ..Default::default() };
            let mut mode = DevMode::build(&wanted, caps.max_copies.min(2)).unwrap();
            assert_eq!(mode.paper(), paper, "{printer}");
            assert_eq!(mode.page().dmOrientation, DMORIENT_PORTRAIT as i16, "{printer}");
            let mut told = PrintOptions { printer: printer.clone(), ..Default::default() };
            mode.tell(&mut told);
            assert_eq!((told.paper, told.copies), (paper, caps.max_copies.min(2)), "{printer}");
            if caps.duplex {
                assert_eq!(told.sides, sides, "{printer}");
            }
            // Some drivers know no greys; the pictures are sent without colour all the same.
            assert_eq!(told.orient, Orient::Auto, "{printer}");
            // As if "Landscape" had been chosen in the printer's own window.
            mode.get_mut().Anonymous1.Anonymous1.dmOrientation = DMORIENT_LANDSCAPE as i16;
            mode.tell(&mut told);
            assert_eq!(told.orient, Orient::Landscape, "{printer}");
        }
    }

    #[test]
    fn saved_settings_of_another_printer_or_driver_are_ignored() {
        for printer in printers() {
            let Ok(plain) = DevMode::build(&PrintOptions { printer: printer.clone(), ..Default::default() }, 1).map(|mut m| m.bytes()) else { continue };
            for own in [
                OwnSettings { printer: printer.clone(), settings: vec![7; 40] },
                OwnSettings { printer: printer.clone(), settings: vec![255; plain.len()] },
                OwnSettings { printer: "another".into(), settings: plain.clone() },
            ] {
                let options = PrintOptions { printer: printer.clone(), own: Some(own), ..Default::default() };
                assert!(DevMode::build(&options, 1).unwrap().bytes() == plain, "{printer}");
            }
        }
    }

    #[test]
    fn a_printer_that_is_gone_is_an_error() {
        let options = PrintOptions { printer: "no such printer".into(), ..Default::default() };
        assert!(matches!(DevMode::build(&options, 1), Err(PrintError::Printer(text)) if !text.is_empty()));
    }
}
