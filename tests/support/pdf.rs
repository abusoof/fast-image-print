//! Reads PDF files back, with what Windows brings along.
#![allow(dead_code)]

use fast_image_print::raster::Raster;
use std::path::Path;
use std::time::{Duration, Instant};
use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
use windows::Storage::StorageFile;
use windows::Storage::Streams::{DataReader, InMemoryRandomAccessStream};
use windows::core::HSTRING;

/// The printer writes on after the job has been handed over, so this waits for a complete file.
pub fn open(path: &Path) -> PdfDocument {
    let started = Instant::now();
    loop {
        let name = HSTRING::from(path);
        let opened = StorageFile::GetFileFromPathAsync(&name).and_then(|f| f.join()).and_then(|f| PdfDocument::LoadFromFileAsync(&f)?.join());
        match opened {
            Ok(document) => return document,
            Err(error) if started.elapsed() > Duration::from_secs(60) => panic!("{}: {error}", path.display()),
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
}

pub fn page(document: &PdfDocument, index: u32, width: u32) -> Raster {
    let (page, stream, options) = (document.GetPage(index).unwrap(), InMemoryRandomAccessStream::new().unwrap(), PdfPageRenderOptions::new().unwrap());
    options.SetDestinationWidth(width).unwrap();
    page.RenderWithOptionsToStreamAsync(&stream, &options).unwrap().join().unwrap();
    let size = stream.Size().unwrap() as u32;
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0).unwrap()).unwrap();
    reader.LoadAsync(size).unwrap().join().unwrap();
    let mut bytes = vec![0; size as usize];
    reader.ReadBytes(&mut bytes).unwrap();
    let picture = image::load_from_memory(&bytes).unwrap().into_rgb8();
    Raster { w: picture.width() as usize, h: picture.height() as usize, px: picture.into_raw() }
}
