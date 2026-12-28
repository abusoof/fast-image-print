//! Windows Imaging Component: every picture codec installed on the computer.

use crate::decode::{on_white, possible, upright};
use crate::raster::Raster;
use image::metadata::Orientation;
use windows::Win32::Foundation::{E_OUTOFMEMORY, E_UNEXPECTED};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::StructuredStorage::{CreateStreamOnHGlobal, PROPBAG2, PROPVARIANT};
use windows::Win32::System::Com::*;
use windows::Win32::System::Variant::{VARIANT, VT_R4};
use windows::core::{GUID, PWSTR, Result, w};

/// The first frame, upright and flattened on white, or `None` when no codec can read it.
pub fn decode(bytes: &[u8]) -> Option<Raster> {
    if bytes.is_empty() {
        return None;
    }
    // SAFETY: plain COM calls on objects that live in this function; `bytes` outlives the stream.
    unsafe { read(bytes) }.ok()
}

unsafe fn factory() -> Result<IWICImagingFactory> {
    unsafe {
        // Harmless when the thread already runs in an apartment of either kind.
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
    }
}

unsafe fn read(bytes: &[u8]) -> Result<Raster> {
    unsafe {
        let factory = factory()?;
        let stream = factory.CreateStream()?;
        stream.InitializeFromMemory(bytes)?;
        let decoder = factory.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
        let frame = decoder.GetFrame(0)?;
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h)?;
        if !possible(w as usize, h as usize) {
            return Err(E_OUTOFMEMORY.into());
        }
        let converter = factory.CreateFormatConverter()?;
        converter.Initialize(&frame, &GUID_WICPixelFormat32bppBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let mut bgra = vec![0; w as usize * h as usize * 4];
        converter.CopyPixels(std::ptr::null(), w * 4, &mut bgra)?;
        let raster = Raster { w: w as usize, h: h as usize, px: on_white(&bgra, [2, 1, 0]) };

        // HEIC codecs already apply the rotation themselves; TIFF only records it.
        let orientation = if decoder.GetContainerFormat()? == GUID_ContainerFormatTiff {
            tiff_orientation(&frame).unwrap_or(Orientation::NoTransforms)
        } else {
            Orientation::NoTransforms
        };
        Ok(upright(raster, orientation))
    }
}

unsafe fn tiff_orientation(frame: &IWICBitmapFrameDecode) -> Option<Orientation> {
    unsafe {
        let mut value = PROPVARIANT::default();
        let metadata = frame.GetMetadataQueryReader().ok()?;
        metadata.GetMetadataByName(w!("/ifd/{ushort=274}"), &mut value).ok()?;
        Orientation::from_exif(u8::try_from(u16::try_from(&value).ok()?).ok()?)
    }
}

/// A picture as a JPEG file. Its rows come from the top, blue first or in greys; `quality` goes up to 1.
pub fn jpeg<'a>(size: (usize, usize), grey: bool, quality: f32, rows: impl Iterator<Item = &'a [u8]>) -> Option<Vec<u8>> {
    let format = if grey { GUID_WICPixelFormat8bppGray } else { GUID_WICPixelFormat24bppBGR };
    // SAFETY: as above.
    unsafe { write(&GUID_ContainerFormatJpeg, format, size, Some(quality), rows) }.ok()
}

#[cfg(test)]
pub fn encode_tiff(picture: &Raster) -> Vec<u8> {
    let bgr: Vec<u8> = picture.px.chunks_exact(3).flat_map(|p| [p[2], p[1], p[0]]).collect();
    let (size, rows) = ((picture.w, picture.h), bgr.chunks(picture.w * 3));
    unsafe { write(&GUID_ContainerFormatTiff, GUID_WICPixelFormat24bppBGR, size, None, rows) }.unwrap()
}

#[cfg(test)]
pub fn encode_cmyk_jpeg(w: usize, h: usize, cmyk: [u8; 4]) -> Vec<u8> {
    let px = cmyk.repeat(w * h);
    unsafe { write(&GUID_ContainerFormatJpeg, GUID_WICPixelFormat32bppCMYK, (w, h), None, px.chunks(w * 4)) }.unwrap()
}

unsafe fn write<'a>(container: &GUID, format: GUID, (w, h): (usize, usize), quality: Option<f32>, rows: impl Iterator<Item = &'a [u8]>) -> Result<Vec<u8>> {
    unsafe {
        let factory = factory()?;
        let stream = CreateStreamOnHGlobal(Default::default(), true)?;
        let encoder = factory.CreateEncoder(container, std::ptr::null())?;
        encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let (mut frame, mut options) = (None, None);
        encoder.CreateNewFrame(&mut frame, &mut options)?;
        let (Some(frame), Some(options)) = (frame, options) else { return Err(E_UNEXPECTED.into()) };
        if let Some(quality) = quality {
            let name = PROPBAG2 { pstrName: PWSTR(w!("ImageQuality").as_ptr().cast_mut()), vt: VT_R4, ..Default::default() };
            options.Write(1, &name, &VARIANT::from(quality))?;
        }
        frame.Initialize(&options)?;
        frame.SetSize(w as u32, h as u32)?;
        let mut accepted = format;
        frame.SetPixelFormat(&mut accepted)?;
        if accepted != format {
            return Err(E_UNEXPECTED.into());
        }
        for row in rows {
            frame.WritePixels(1, row.len() as u32, row)?;
        }
        frame.Commit()?;
        encoder.Commit()?;
        let mut stat = STATSTG::default();
        stream.Stat(&mut stat, STATFLAG_NONAME)?;
        let mut out = vec![0u8; stat.cbSize as usize];
        stream.Seek(0, STREAM_SEEK_SET, None)?;
        stream.Read(out.as_mut_ptr().cast(), out.len() as u32, None).ok()?;
        Ok(out)
    }
}
