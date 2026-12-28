//! Hands finished pictures to Windows for printing.

use super::devmode::DevMode;
use super::{Photo, PrintError, PrintOptions};
use crate::layout::{Rect, Sheet};
use crate::raster::Raster;
use rayon::prelude::*;
use std::path::Path;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFOHEADER, CreateDCW, DIB_RGB_COLORS, DeleteDC, GET_DEVICE_CAPS_INDEX, GetDeviceCaps, HALFTONE, HDC, HORZRES, LOGPIXELSX, LOGPIXELSY,
    PHYSICALHEIGHT, PHYSICALOFFSETX, PHYSICALOFFSETY, PHYSICALWIDTH, SRCCOPY, SetStretchBltMode, StretchDIBits, VERTRES,
};
use windows::Win32::Storage::Xps::{AbortDoc, DOCINFOW, EndDoc, EndPage, StartDocW, StartPage};
use windows::core::{HSTRING, PCWSTR};

/// Where the sheets of a job go.
pub(super) trait Device {
    /// The form in which it takes pictures.
    type Picture: Send + 'static;
    /// Gives a finished picture that form. Several are in the making at once.
    fn form(picture: Dib) -> Option<Self::Picture>;
    /// A photo that needs no work at all, as there is nothing to be done to it.
    fn as_it_is(_: &Photo) -> Option<Self::Picture> {
        None
    }
    /// The paper; nothing if every picture stays alone and as large as it is.
    fn sheet(&self) -> Option<Sheet>;
    /// Dots per inch, across and down.
    fn dpi(&self) -> (f32, f32);
    fn begin(&mut self, title: &str) -> Result<(), PrintError>;
    /// Prints one side of a sheet with these photos of the job; without any it stays blank.
    fn side(&mut self, pictures: &[(usize, Self::Picture)]) -> Result<(), PrintError>;
    fn finish(&mut self) -> Result<(), PrintError>;
    /// Withdraws what has been sent so far.
    fn abort(&mut self);
}

/// A finished picture in the form Windows prints.
pub(super) struct Dib {
    pub w: usize,
    pub h: usize,
    /// One byte for each pixel, not three.
    pub grey: bool,
    /// Rows from the bottom up, blue first, each filled up to a multiple of four bytes.
    px: Vec<u8>,
    pub place: Spot,
}

/// A place on the paper in dots of the printer, from the first one that can be reached.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Spot {
    pub x: i32,
    pub y: i32,
    pub across: i32,
    pub down: i32,
    /// The picture lies on its side, turned a quarter clockwise.
    pub turned: bool,
}

impl Dib {
    /// The part of a page that is to show.
    pub fn of(page: &Raster, part: Rect, colour: bool, place: Spot) -> Dib {
        let span = |from: f32, long: f32, size: usize| {
            let first = ((from * size as f32).round() as usize).min(size - 1);
            (first, ((long * size as f32).round() as usize).clamp(1, size - first))
        };
        let ((left, w), (top, h)) = (span(part.x, part.w, page.w), span(part.y, part.h, page.h));
        let row = |y: usize| &page.px[((top + y) * page.w + left) * 3..][..w * 3];
        let coloured = |y: usize| row(y).as_chunks::<3>().0.iter().any(|p| p[0] != p[1] || p[1] != p[2]);
        let grey = !colour || !(0..h).into_par_iter().with_min_len(64).any(coloured);
        let line = (w * if grey { 1 } else { 3 }).next_multiple_of(4);
        let mut px = vec![0; line * h];
        px.par_chunks_exact_mut(line).enumerate().with_min_len(32).for_each(|(i, out)| {
            let from = row(h - 1 - i).as_chunks::<3>().0;
            if grey {
                for (o, p) in out.iter_mut().zip(from) {
                    *o = ((p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114 + 500) / 1000) as u8;
                }
            } else {
                for (o, p) in out.as_chunks_mut::<3>().0.iter_mut().zip(from) {
                    *o = [p[2], p[1], p[0]];
                }
            }
        });
        Dib { w, h, grey, px, place }
    }

    /// The rows from the top down, without what fills them up.
    pub fn rows(&self) -> impl Iterator<Item = &[u8]> {
        let used = self.w * if self.grey { 1 } else { 3 };
        self.px.chunks_exact(used.next_multiple_of(4)).rev().map(move |row| &row[..used])
    }

    #[cfg(test)]
    pub fn rgb(&self, x: usize, y: usize) -> [u8; 3] {
        let bytes = if self.grey { 1 } else { 3 };
        let at = (self.h - 1 - y) * (self.w * bytes).next_multiple_of(4) + x * bytes;
        if self.grey { [self.px[at]; 3] } else { [self.px[at + 2], self.px[at + 1], self.px[at]] }
    }
}

/// A printer of Windows.
pub(super) struct Gdi {
    dc: HDC,
    margin: f32,
    output: Option<HSTRING>,
}

impl Gdi {
    pub fn open(options: &PrintOptions, copies: u32, output: Option<&Path>) -> Result<Gdi, PrintError> {
        let mode = DevMode::build(options, copies)?;
        let dc = unsafe { CreateDCW(PCWSTR::null(), &HSTRING::from(&mode.printer), PCWSTR::null(), Some(mode.get())) };
        if dc.is_invalid() {
            return Err(PrintError::last());
        }
        Ok(Gdi { dc, margin: options.margin, output: output.map(HSTRING::from) })
    }

    fn cap(&self, what: GET_DEVICE_CAPS_INDEX) -> f32 {
        unsafe { GetDeviceCaps(Some(self.dc), what) as f32 }
    }

    fn draw(&self, picture: &Dib) -> Result<(), PrintError> {
        let mut info = Info {
            header: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: picture.w as i32,
                biHeight: picture.h as i32,
                biPlanes: 1,
                biBitCount: if picture.grey { 8 } else { 24 },
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            greys: [0; 256],
        };
        for (grey, i) in info.greys.iter_mut().zip(0u32..) {
            *grey = i * 0x01_0101;
        }
        let (w, h) = (picture.w as i32, picture.h as i32);
        let lines = unsafe {
            StretchDIBits(
                self.dc,
                picture.place.x,
                picture.place.y,
                picture.place.across,
                picture.place.down,
                0,
                0,
                w,
                h,
                Some(picture.px.as_ptr().cast()),
                (&raw const info).cast(),
                DIB_RGB_COLORS,
                SRCCOPY,
            )
        };
        if lines <= 0 { Err(PrintError::last()) } else { Ok(()) }
    }
}

/// The head of a picture with the colours of its greys, blue first.
#[repr(C)]
struct Info {
    header: BITMAPINFOHEADER,
    greys: [u32; 256],
}

/// Functions of the spooler return a number that is not positive when they fail.
fn worked(result: i32) -> Result<(), PrintError> {
    if result > 0 { Ok(()) } else { Err(PrintError::last()) }
}

impl Device for Gdi {
    type Picture = Dib;

    fn form(picture: Dib) -> Option<Dib> {
        Some(picture)
    }

    fn sheet(&self) -> Option<Sheet> {
        let (x, y) = self.dpi();
        let (across, down) = (|what| self.cap(what) / x * 25.4, |what| self.cap(what) / y * 25.4);
        Some(Sheet {
            w: across(PHYSICALWIDTH),
            h: down(PHYSICALHEIGHT),
            printable: Rect { x: across(PHYSICALOFFSETX), y: down(PHYSICALOFFSETY), w: across(HORZRES), h: down(VERTRES) },
            margin: self.margin,
        })
    }

    fn dpi(&self) -> (f32, f32) {
        (self.cap(LOGPIXELSX).max(1.0), self.cap(LOGPIXELSY).max(1.0))
    }

    fn begin(&mut self, title: &str) -> Result<(), PrintError> {
        let title = HSTRING::from(title);
        let doc = DOCINFOW {
            cbSize: size_of::<DOCINFOW>() as i32,
            lpszDocName: PCWSTR(title.as_ptr()),
            lpszOutput: self.output.as_ref().map_or(PCWSTR::null(), |o| PCWSTR(o.as_ptr())),
            ..Default::default()
        };
        worked(unsafe { StartDocW(self.dc, &doc) })
    }

    fn side(&mut self, pictures: &[(usize, Dib)]) -> Result<(), PrintError> {
        worked(unsafe { StartPage(self.dc) })?;
        unsafe { SetStretchBltMode(self.dc, HALFTONE) };
        pictures.iter().try_for_each(|(_, p)| self.draw(p))?;
        worked(unsafe { EndPage(self.dc) })
    }

    fn finish(&mut self) -> Result<(), PrintError> {
        worked(unsafe { EndDoc(self.dc) })
    }

    fn abort(&mut self) {
        unsafe { AbortDoc(self.dc) };
    }
}

impl Drop for Gdi {
    fn drop(&mut self) {
        let _ = unsafe { DeleteDC(self.dc) };
    }
}
