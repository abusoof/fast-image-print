//! Opens photos: JPEG through a fast decoder that can shrink while decoding, other
//! common formats through `image`, and the rest (HEIC, TIFF, camera raw) through the
//! codecs installed in Windows.

use crate::raster::Raster;
use crate::wic;
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageReader};
use std::io::Cursor;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use zune_core::bytestream::ZCursor;
use zune_core::colorspace::ColorSpace;
use zune_core::options::{DecoderOptions, JpegScale};
use zune_jpeg::JpegDecoder;

/// Where a picture comes from. Pasted pictures only exist in memory.
#[derive(Clone)]
pub enum Source {
    File(PathBuf),
    Memory(Arc<Raster>),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum DecodeError {
    /// The file is gone or cannot be read.
    Missing(String),
    /// No decoder on this computer knows the format.
    Unsupported,
    Corrupt(String),
}

/// An upright picture, possibly decoded at reduced size.
pub struct Picture {
    pub raster: Raster,
    /// Upright size of the original in pixels.
    pub full: (usize, usize),
    /// Dots per inch the file claims, when it is believable for a scan.
    pub dpi: Option<f32>,
}

pub(crate) const EXTENSIONS: [&str; 15] = ["jpg", "jpeg", "jpe", "jfif", "png", "bmp", "dib", "gif", "webp", "tif", "tiff", "heic", "heif", "avif", "jxr"];

/// Decodes to upright RGB. The result may be smaller than the original to save time,
/// but its long side has at least `enough` pixels if the original does.
pub fn decode(source: &Source, enough: usize) -> Result<Picture, DecodeError> {
    let path = match source {
        Source::Memory(r) => {
            return Ok(Picture { raster: Raster::clone(r), full: (r.w, r.h), dpi: None });
        }
        Source::File(path) => path,
    };
    let bytes = std::fs::read(path).map_err(|e| DecodeError::Missing(e.to_string()))?;
    open(&bytes, enough)
}

/// The same for the bytes of a file.
pub(crate) fn open(bytes: &[u8], enough: usize) -> Result<Picture, DecodeError> {
    // A decoder tripping over a damaged file must cost one picture, not the whole batch.
    catch_unwind(AssertUnwindSafe(|| decode_bytes(bytes, enough))).unwrap_or_else(|_| Err(DecodeError::Corrupt("decoder failed".into())))
}

/// Whether the extension belongs to a picture this program can try to open.
pub fn is_image_path(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| EXTENSIONS.iter().any(|known| e.eq_ignore_ascii_case(known)))
}

fn decode_bytes(bytes: &[u8], enough: usize) -> Result<Picture, DecodeError> {
    let ours = if bytes.starts_with(&[0xFF, 0xD8]) {
        jpeg(bytes, enough)
    } else if image::guess_format(bytes).is_ok_and(|f| f.reading_enabled()) {
        other(bytes)
    } else {
        Err(None)
    };
    ours.or_else(|error| {
        let raster = wic::decode(bytes).ok_or_else(|| error.map_or(DecodeError::Unsupported, DecodeError::Corrupt))?;
        Ok(Picture { full: (raster.w, raster.h), raster, dpi: None })
    })
}

/// Whether a picture can have so many pixels. More do not fit into the memory of a normal computer.
pub(crate) fn possible(w: usize, h: usize) -> bool {
    w.saturating_mul(h) <= 400_000_000
}

fn jpeg(bytes: &[u8], enough: usize) -> Result<Picture, Option<String>> {
    let options = DecoderOptions::new_fast().jpeg_set_out_colorspace(ColorSpace::RGB).set_max_width(65_535).set_max_height(65_535);
    let run = |scale: Option<JpegScale>| {
        let options = options.jpeg_set_scale(scale);
        let mut decoder = JpegDecoder::new_with_options(ZCursor::new(bytes), options);
        let px = decoder.decode().map_err(|e| Some(e.to_string()))?;
        let (w, h) = decoder.output_dimensions().ok_or(None)?;
        if px.len() != w * h * 3 {
            return Err(Some(format!("{} bytes for {w} x {h} pixels", px.len())));
        }
        Ok((Raster { w, h, px }, decoder))
    };
    let mut headers = JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    headers.decode_headers().map_err(|e| Some(e.to_string()))?;
    let (w, h) = headers.dimensions().ok_or(None)?;
    if !possible(w, h) {
        return Err(Some(format!("{w} x {h} pixels")));
    }

    let scale = [JpegScale::Eighth, JpegScale::Quarter, JpegScale::Half].into_iter().find(|s| w.max(h) / s.denominator() >= enough);
    let (raster, decoder) = match run(scale) {
        Err(_) if scale.is_some() => run(None)?,
        result => result?,
    };
    let orientation = decoder.exif().and_then(|e| Orientation::from_exif_chunk(e)).unwrap_or(Orientation::NoTransforms);
    let dpi = decoder.info().and_then(|i| {
        let per_inch = match i.pixel_density {
            1 => 1.0,
            2 => 2.54,
            _ => return None,
        };
        let dpi = i.x_density as f32 * per_inch;
        (i.x_density == i.y_density && (100.0..=1200.0).contains(&dpi)).then_some(dpi)
    });
    let turned = matches!(orientation, Orientation::Rotate90 | Orientation::Rotate270 | Orientation::Rotate90FlipH | Orientation::Rotate270FlipH);
    Ok(Picture { raster: upright(raster, orientation), full: if turned { (h, w) } else { (w, h) }, dpi })
}

fn other(bytes: &[u8]) -> Result<Picture, Option<String>> {
    let failed = |e: image::ImageError| Some(e.to_string());
    let reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(|_| None)?;
    let mut decoder = reader.into_decoder().map_err(failed)?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let (w, h) = decoder.dimensions();
    let (w, h) = (w as usize, h as usize);
    if !possible(w, h) {
        return Err(Some(format!("{w} x {h} pixels")));
    }
    let picture = DynamicImage::from_decoder(decoder).map_err(failed)?;
    let px = if picture.color().has_alpha() { on_white(&picture.into_rgba8(), [0, 1, 2]) } else { picture.into_rgb8().into_raw() };
    let raster = upright(Raster { w, h, px }, orientation);
    Ok(Picture { full: (raster.w, raster.h), raster, dpi: None })
}

/// Drops the alpha channel of 4-byte pixels by laying them on white paper.
/// `rgb` says where red, green and blue sit within a pixel.
pub(crate) fn on_white(px: &[u8], rgb: [usize; 3]) -> Vec<u8> {
    px.chunks_exact(4)
        .flat_map(|p| {
            let a = p[3] as u32;
            rgb.map(|c| ((p[c] as u32 * a + 255 * (255 - a) + 127) / 255) as u8)
        })
        .collect()
}

pub(crate) fn upright(r: Raster, orientation: Orientation) -> Raster {
    match orientation {
        Orientation::NoTransforms => r,
        Orientation::Rotate90 => r.rotated(1),
        Orientation::Rotate180 => r.rotated(2),
        Orientation::Rotate270 => r.rotated(3),
        Orientation::FlipHorizontal => r.flipped(),
        Orientation::FlipVertical => r.rotated(2).flipped(),
        Orientation::Rotate90FlipH => r.rotated(1).flipped(),
        Orientation::Rotate270FlipH => r.rotated(3).flipped(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wic;
    use image::ImageEncoder;
    use image::codecs::{jpeg::JpegEncoder, png::PngEncoder};

    /// Four coloured quarters, so every turn and mirror is recognisable.
    fn quarters(w: usize, h: usize) -> Raster {
        let mut r = Raster::filled(w, h, [230, 230, 40]);
        for y in 0..h {
            for x in 0..w {
                match (x < w / 2, y < h / 2) {
                    (true, true) => r.set(x, y, [220, 30, 30]),
                    (false, true) => r.set(x, y, [30, 200, 30]),
                    (true, false) => r.set(x, y, [30, 30, 220]),
                    _ => {}
                }
            }
        }
        r
    }

    fn assert_quarters(r: &Raster, what: &str) {
        let expected = quarters(r.w, r.h);
        for (x, y) in [(1, 1), (3, 1), (1, 3), (3, 3)] {
            let (x, y) = (r.w * x / 4, r.h * y / 4);
            let (got, want) = (r.get(x, y), expected.get(x, y));
            let off = got.iter().zip(want).map(|(a, b)| a.abs_diff(b)).max().unwrap();
            assert!(off < 25, "{what}: {got:?} instead of {want:?} at {x},{y}");
        }
    }

    fn jpeg(r: &Raster, exif_orientation: Option<u8>) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = JpegEncoder::new_with_quality(&mut out, 95);
        if let Some(o) = exif_orientation {
            let tag = [b"II*\0".as_slice(), &[8, 0, 0, 0, 1, 0, 0x12, 1, 3, 0, 1, 0, 0, 0, o, 0, 0, 0, 0, 0, 0, 0]];
            encoder.set_exif_metadata(tag.concat()).unwrap();
        }
        encoder.encode(&r.px, r.w as u32, r.h as u32, image::ExtendedColorType::Rgb8).unwrap();
        out
    }

    /// Opening it at full size would take 13 GB, and with them the whole program.
    #[test]
    fn a_damaged_file_that_claims_to_be_huge_is_refused() {
        let mut bytes = jpeg(&quarters(64, 48), None);
        let size = bytes.windows(4).position(|b| b[..2] == [0xFF, 0xC0]).unwrap() + 5;
        bytes[size..size + 4].fill(0xFF);
        assert!(matches!(super::open(&bytes, 1000), Err(DecodeError::Corrupt(_))));
        let mut bitmap = Vec::new();
        image::codecs::bmp::BmpEncoder::new(&mut bitmap).encode(&[0; 12], 2, 2, image::ExtendedColorType::Rgb8).unwrap();
        for at in [18, 22] {
            bitmap[at..at + 4].copy_from_slice(&40_000u32.to_le_bytes());
        }
        assert_eq!(super::open(&bitmap, 1000).map(|p| p.full), Err(DecodeError::Corrupt("40000 x 40000 pixels".into())));
        // A photo of 200 million pixels is a photo.
        assert!(possible(16320, 12240) && !possible(65535, 65535));
    }

    /// Writes `bytes` to a uniquely named temporary file that is removed on drop.
    struct TempFile(PathBuf);
    impl TempFile {
        fn new(name: &str, bytes: &[u8]) -> Self {
            let path = std::env::temp_dir().join(format!("fip-{}-{name}", std::process::id()));
            std::fs::write(&path, bytes).unwrap();
            TempFile(path)
        }
        fn source(&self) -> Source {
            Source::File(self.0.clone())
        }
    }
    impl Drop for TempFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn open(name: &str, bytes: &[u8]) -> Result<Picture, DecodeError> {
        decode(&TempFile::new(name, bytes).source(), usize::MAX)
    }

    #[test]
    fn all_eight_exif_orientations_decode_upright() {
        let upright = quarters(96, 64);
        let (w, h) = (96, 64);
        for o in 1..=8u8 {
            // Where row `r`, column `c` of the stored picture belongs in the upright one.
            let place = |r: usize, c: usize| match o {
                1 => (c, r),
                2 => (w - 1 - c, r),
                3 => (w - 1 - c, h - 1 - r),
                4 => (c, h - 1 - r),
                5 => (r, c),
                6 => (w - 1 - r, c),
                7 => (w - 1 - r, h - 1 - c),
                _ => (r, h - 1 - c),
            };
            let (sw, sh) = if o < 5 { (w, h) } else { (h, w) };
            let mut stored = Raster::filled(sw, sh, [0; 3]);
            for r in 0..sh {
                for c in 0..sw {
                    let (x, y) = place(r, c);
                    stored.set(c, r, upright.get(x, y));
                }
            }
            let picture = open(&format!("exif{o}.jpg"), &jpeg(&stored, Some(o))).unwrap();
            assert_eq!(picture.full, (w, h), "orientation {o}");
            assert_quarters(&picture.raster, &format!("orientation {o}"));
        }
    }

    #[test]
    fn reduced_decode_is_never_smaller_than_asked() {
        let file = TempFile::new("big.jpg", &jpeg(&quarters(2400, 1600), Some(6)));
        for enough in [250, 300, 900, 1200, 2399, 2400, 9000] {
            let p = decode(&file.source(), enough).unwrap();
            assert_eq!(p.full, (1600, 2400));
            let long = p.raster.w.max(p.raster.h);
            assert!(long >= enough.min(2400), "asked for {enough}, got {long}");
            assert_quarters_turned(&p.raster);
        }
        let small = decode(&file.source(), 300).unwrap().raster;
        assert!(small.h <= 600, "decoded {} rows for 300", small.h);
    }

    fn assert_quarters_turned(r: &Raster) {
        assert_quarters(&r.rotated(3), "turned back");
    }

    #[test]
    fn broken_and_missing_files_are_errors_not_panics() {
        let mut cut = jpeg(&quarters(200, 200), None);
        cut.truncate(300);
        assert!(matches!(open("cut.jpg", &cut), Err(DecodeError::Corrupt(_))));
        assert!(matches!(open("noise.jpg", &[0x5a; 4000]), Err(DecodeError::Unsupported)));
        assert!(matches!(open("empty.png", &[]), Err(DecodeError::Unsupported)));
        let gone = Source::File("C:/no/such/picture.jpg".into());
        assert!(matches!(decode(&gone, 100), Err(DecodeError::Missing(_))));
    }

    #[test]
    fn gray_jpeg_becomes_rgb() {
        let mut out = Vec::new();
        let gray = vec![90u8; 40 * 30];
        JpegEncoder::new(&mut out).encode(&gray, 40, 30, image::ExtendedColorType::L8).unwrap();
        let r = open("gray.jpg", &out).unwrap().raster;
        assert_eq!((r.w, r.h, r.px.len()), (40, 30, 3600));
        assert!(r.px.iter().all(|v| v.abs_diff(90) < 4));
    }

    #[test]
    fn cmyk_jpeg_keeps_its_colours() {
        // Full magenta and yellow without cyan or black prints red.
        let bytes = wic::encode_cmyk_jpeg(64, 48, [0, 255, 255, 0]);
        let [r, g, b] = open("cmyk.jpg", &bytes).unwrap().raster.get(32, 24);
        assert!(r > 200 && g < 70 && b < 70, "{r} {g} {b}");
    }

    #[test]
    fn transparent_png_is_flattened_on_white() {
        let mut out = Vec::new();
        let px = [[0, 0, 0, 0], [0, 0, 0, 255], [0, 0, 0, 128], [255, 0, 0, 255]].concat();
        PngEncoder::new(&mut out).write_image(&px, 4, 1, image::ExtendedColorType::Rgba8).unwrap();
        let r = open("alpha.png", &out).unwrap().raster;
        assert_eq!(r.get(0, 0), [255; 3]);
        assert_eq!(r.get(1, 0), [0; 3]);
        assert!(r.get(2, 0)[0].abs_diff(127) <= 1);
        assert_eq!(r.get(3, 0), [255, 0, 0]);
    }

    #[test]
    fn tiff_opens_through_windows_codecs() {
        let picture = open("scan.tif", &wic::encode_tiff(&quarters(80, 60))).unwrap();
        assert_eq!(picture.full, (80, 60));
        assert_quarters(&picture.raster, "tiff");
    }

    #[test]
    fn wrong_extension_does_not_matter() {
        let mut out = Vec::new();
        let q = quarters(40, 40);
        PngEncoder::new(&mut out).write_image(&q.px, 40, 40, image::ExtendedColorType::Rgb8).unwrap();
        assert!(open("really-a-png.jpg", &out).unwrap().raster == q);
    }

    #[test]
    fn arabic_file_names_open() {
        let picture = open("صورة الهوية ٢.jpg", &jpeg(&quarters(64, 64), None)).unwrap();
        assert_quarters(&picture.raster, "arabic name");
    }

    #[test]
    fn memory_source_is_returned_as_is() {
        let q = Arc::new(quarters(30, 20));
        let p = decode(&Source::Memory(q.clone()), 5).unwrap();
        assert!(p.raster == *q && p.full == (30, 20));
    }

    #[test]
    fn image_extensions_are_recognised_in_any_case() {
        for yes in ["a.JPG", "b.jpeg", "c.PNG", "d.heic", "e.tiff", "f.webp"] {
            assert!(is_image_path(Path::new(yes)), "{yes}");
        }
        for no in ["a.pdf", "b.txt", "c", "Thumbs.db"] {
            assert!(!is_image_path(Path::new(no)), "{no}");
        }
    }
}
