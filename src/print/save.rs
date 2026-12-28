//! Writes finished photos into files instead of printing them: all into one PDF, or each into a
//! picture of its own.

use super::job::{Copies, send};
use super::spool::{Device, Dib, Spot};
use super::{Job, Photo, PrintError, PrintOptions, Progress, Quality, Summary};
use crate::decode::Source;
use crate::layout::{Rect, Sheet};
use crate::pipeline::Edit;
use crate::wic;
use std::fmt::Write as _;
use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// Writes the pages that would be printed into a PDF, on paper of this size in millimetres. A file
/// that has the name already is replaced when the new one is complete.
pub fn save_pdf(job: &Job, paper: (f32, f32), to: &Path, cancel: &AtomicBool, progress: &dyn Fn(Progress)) -> Result<Summary, PrintError> {
    send(&mut Pdf::new(job.options, paper, to)?, job, Copies::NONE, cancel, progress)
}

/// Writes every picture into a JPEG file, as large as it is in the photo. A single one gets the name
/// `to`, even if another file has it; several are numbered and leave all other files alone. Of the
/// options for printing none has a meaning here.
pub fn save_pictures(job: &Job, to: &Path, cancel: &AtomicBool, progress: &dyn Fn(Progress)) -> Result<Summary, PrintError> {
    let options = PrintOptions { quality: Quality::High, ..Default::default() };
    let job = Job { title: job.title.clone(), options: &options, output: None, ..*job };
    send(&mut Folder::new(to, job.count), &job, Copies::NONE, cancel, progress)
}

/// The name `to` for a picture, or another one if a photo of the list has it: that one is still needed
/// as it is.
pub fn spare(to: &Path, photos: &[PathBuf]) -> PathBuf {
    let is_one = to.canonicalize().is_ok_and(|to| photos.iter().any(|photo| photo.canonicalize().is_ok_and(|photo| photo == to)));
    if !is_one {
        return to.into();
    }
    let stem = to.file_stem().unwrap_or_default().to_string_lossy();
    let mut others = (2..).map(|i| to.with_file_name(format!("{stem} ({i}).jpg")));
    others.find(|path| !path.exists()).unwrap_or_else(|| to.into())
}

/// A file that gets its name when it is complete. Until then the one that had the name stays.
struct Unfinished {
    file: Option<BufWriter<File>>,
    at: PathBuf,
    to: PathBuf,
}

impl Unfinished {
    fn new(to: &Path) -> io::Result<Unfinished> {
        if to.exists() {
            // Another program may be using it. That is better known before all the work than after.
            OpenOptions::new().write(true).open(to)?;
        }
        let mut at = to.to_path_buf().into_os_string();
        at.push(format!(".{}.part", std::process::id()));
        let file = Some(BufWriter::with_capacity(1 << 20, File::create(&at)?));
        Ok(Unfinished { file, at: at.into(), to: to.into() })
    }

    fn finish(&mut self) -> io::Result<()> {
        if let Some(file) = self.file.take() {
            file.into_inner()?;
            std::fs::rename(&self.at, &self.to)?;
        }
        Ok(())
    }
}

impl Write for Unfinished {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.file.as_mut().map_or(Ok(0), |file| file.write(bytes))
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.as_mut().map_or(Ok(()), |file| file.flush())
    }
}

impl Drop for Unfinished {
    fn drop(&mut self) {
        // It can only be removed when it is closed. After a good end it is not there any more.
        if let Some(file) = self.file.take() {
            let _ = file.into_parts();
        }
        let _ = std::fs::remove_file(&self.at);
    }
}

/// The pages of a job as a PDF. Each is written as soon as it is made, so a long file takes no more
/// memory than a short one.
struct Pdf {
    sheet: Sheet,
    dpi: f32,
    file: Unfinished,
    written: usize,
    /// Where the objects of the file begin. The first two are the catalogue and the list of pages.
    objects: Vec<usize>,
    /// The numbers of those that are pages.
    pages: Vec<usize>,
}

const CATALOGUE: usize = 1;
const PAGES: usize = 2;

/// A picture in the form a PDF holds it.
struct Jpeg {
    w: usize,
    h: usize,
    grey: bool,
    bytes: Vec<u8>,
    place: Spot,
}

impl Pdf {
    fn new(options: &PrintOptions, (w, h): (f32, f32), to: &Path) -> Result<Pdf, PrintError> {
        // Finer than a screen shows and good on paper, but light enough to be sent around.
        let dpi = match options.quality {
            Quality::Draft => 150.0,
            Quality::Normal => 200.0,
            Quality::High => 300.0,
        };
        let sheet = Sheet { w, h, printable: Rect { x: 0.0, y: 0.0, w, h }, margin: options.margin };
        let mut pdf = Pdf { sheet, dpi, file: Unfinished::new(to)?, written: 0, objects: vec![0; PAGES], pages: Vec::new() };
        // The bytes above 127 tell other programs that this is no text.
        pdf.write(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n")?;
        Ok(pdf)
    }

    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.written += bytes.len();
        self.file.write_all(bytes)
    }

    /// Writes an object and gives it the next number.
    fn add(&mut self, head: &str, stream: Option<&[u8]>) -> io::Result<usize> {
        self.objects.push(0);
        let number = self.objects.len();
        self.put(number, head, stream)?;
        Ok(number)
    }

    fn put(&mut self, number: usize, head: &str, stream: Option<&[u8]>) -> io::Result<()> {
        self.objects[number - 1] = self.written;
        self.write(format!("{number} 0 obj\n<<{head}").as_bytes())?;
        match stream {
            None => self.write(b">>\nendobj\n"),
            Some(bytes) => {
                self.write(format!("/Length {}>>\nstream\n", bytes.len()).as_bytes())?;
                self.write(bytes)?;
                self.write(b"\nendstream\nendobj\n")
            }
        }
    }

    fn page(&mut self, pictures: &[(usize, Jpeg)]) -> io::Result<()> {
        // A PDF counts 72 points to an inch, and from the lower edge.
        let points = |dots: i32| dots as f32 / self.dpi * 72.0;
        let (w, h) = (self.sheet.w / 25.4 * 72.0, self.sheet.h / 25.4 * 72.0);
        let place =
            |Spot { x, y, across, down, .. }: Spot| format!("{:.2} 0 0 {:.2} {:.2} {:.2}", points(across), points(down), points(x), h - points(y + down));
        let places: Vec<String> = pictures.iter().map(|(_, picture)| place(picture.place)).collect();
        let (mut names, mut drawing) = (String::new(), String::new());
        for ((i, (_, picture)), place) in pictures.iter().enumerate().zip(places) {
            let (w, h, colours) = (picture.w, picture.h, if picture.grey { "Gray" } else { "RGB" });
            let head = format!("/Type/XObject/Subtype/Image/Width {w}/Height {h}/ColorSpace/Device{colours}/BitsPerComponent 8/Filter/DCTDecode");
            let number = self.add(&head, Some(&picture.bytes))?;
            let _ = write!(names, "/P{i} {number} 0 R");
            let _ = writeln!(drawing, "q {place} cm /P{i} Do Q");
        }
        let drawing = self.add("", Some(drawing.as_bytes()))?;
        // On paper a wide picture lies on its side. On a screen the page is turned back.
        let on_its_side = pictures.iter().all(|(_, picture)| picture.place.turned);
        let turn = if on_its_side { "/Rotate 270" } else { "" };
        let head = format!("/Type/Page/Parent {PAGES} 0 R/MediaBox[0 0 {w:.2} {h:.2}]{turn}/Resources<</XObject<<{names}>>>>/Contents {drawing} 0 R");
        let number = self.add(&head, None)?;
        self.pages.push(number);
        Ok(())
    }

    fn end(&mut self) -> io::Result<()> {
        let pages: String = self.pages.iter().map(|number| format!("{number} 0 R ")).collect();
        self.put(PAGES, &format!("/Type/Pages/Count {}/Kids[{pages}]", self.pages.len()), None)?;
        self.put(CATALOGUE, &format!("/Type/Catalog/Pages {PAGES} 0 R"), None)?;
        let (index, count) = (self.written, self.objects.len() + 1);
        // Every line of the index has 20 bytes.
        let lines: String = self.objects.iter().map(|at| format!("{at:010} 00000 n \n")).collect();
        self.write(
            format!("xref\n0 {count}\n0000000000 65535 f \n{lines}trailer\n<</Size {count}/Root {CATALOGUE} 0 R>>\nstartxref\n{index}\n%%EOF\n").as_bytes(),
        )?;
        self.file.finish()
    }
}

impl Device for Pdf {
    type Picture = Jpeg;

    fn form(picture: Dib) -> Option<Jpeg> {
        let Dib { w, h, grey, place, .. } = picture;
        Some(Jpeg { w, h, grey, bytes: wic::jpeg((w, h), grey, 0.85, picture.rows())?, place })
    }

    fn sheet(&self) -> Option<Sheet> {
        Some(self.sheet)
    }

    fn dpi(&self) -> (f32, f32) {
        (self.dpi, self.dpi)
    }

    fn begin(&mut self, _: &str) -> Result<(), PrintError> {
        Ok(())
    }

    fn side(&mut self, pictures: &[(usize, Jpeg)]) -> Result<(), PrintError> {
        Ok(self.page(pictures)?)
    }

    fn finish(&mut self) -> Result<(), PrintError> {
        Ok(self.end()?)
    }

    /// The unfinished file goes by itself.
    fn abort(&mut self) {}
}

/// Every picture in a file of its own.
struct Folder {
    to: PathBuf,
    /// The names of several, which still lack their numbers.
    stem: Option<String>,
    digits: usize,
    /// What has been written so far.
    made: Vec<PathBuf>,
}

impl Folder {
    fn new(to: &Path, count: usize) -> Folder {
        let digits = count.to_string().len().max(2);
        let mut folder = Folder { to: to.into(), stem: None, digits, made: Vec::new() };
        if count > 1 {
            let name = to.file_stem().unwrap_or_default().to_string_lossy();
            let stems = (1..).map(|i| if i == 1 { name.to_string() } else { format!("{name} ({i})") });
            // The first that no other file has.
            folder.stem = stems.into_iter().find(|stem| !(0..count).any(|index| folder.path(stem, index).exists()));
        }
        folder
    }

    fn path(&self, stem: &str, index: usize) -> PathBuf {
        self.to.with_file_name(format!("{stem} {:0digits$}.jpg", index + 1, digits = self.digits))
    }

    fn write(&mut self, index: usize, bytes: &[u8]) -> io::Result<()> {
        let Some(stem) = &self.stem else {
            let mut file = Unfinished::new(&self.to)?;
            file.write_all(bytes)?;
            return file.finish();
        };
        let path = self.path(stem, index);
        let mut file = File::create_new(&path)?;
        self.made.push(path);
        file.write_all(bytes)
    }
}

impl Device for Folder {
    type Picture = Vec<u8>;

    fn form(picture: Dib) -> Option<Vec<u8>> {
        wic::jpeg((picture.w, picture.h), picture.grey, 0.92, picture.rows())
    }

    /// A photo that is to stay as it is does not have to get worse by being written once more.
    fn as_it_is(photo: &Photo) -> Option<Vec<u8>> {
        let Source::File(path) = &photo.source else { return None };
        let bytes = (photo.edit == Edit::UNTOUCHED).then(|| std::fs::read(path).ok())??;
        bytes.starts_with(&[0xFF, 0xD8, 0xFF]).then_some(bytes)
    }

    fn sheet(&self) -> Option<Sheet> {
        None
    }

    fn dpi(&self) -> (f32, f32) {
        (300.0, 300.0)
    }

    fn begin(&mut self, _: &str) -> Result<(), PrintError> {
        Ok(())
    }

    fn side(&mut self, pictures: &[(usize, Vec<u8>)]) -> Result<(), PrintError> {
        Ok(pictures.iter().try_for_each(|(index, bytes)| self.write(*index, bytes))?)
    }

    fn finish(&mut self) -> Result<(), PrintError> {
        Ok(())
    }

    fn abort(&mut self) {
        for path in self.made.drain(..) {
            let _ = std::fs::remove_file(path);
        }
    }
}
